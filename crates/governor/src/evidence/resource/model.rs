use super::*;
pub(super) const GRANT: &str = "korg/resource/grant/v1";
pub(super) const INTENT: &str = "korg/resource/request/v1";
const COMMIT: &str = "korg/resource/commit/v1";
pub(super) const INVENTORY: &str = "korg/resource/inventory/v1";
pub(super) const OBSERVED: &str = "korg/resource/witnessed-grant/v1";
const CLOSED: &str = "korg/resource/closed/v1";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Signed<T> {
    pub body: T,
    pub signature: String,
}
impl<T: Serialize> Signed<T> {
    pub fn new(body: T, key: &SigningKey, domain: &str) -> Result<Self> {
        Ok(Self {
            signature: sign(key, domain, &body)?,
            body,
        })
    }
    pub fn verify(&self, pin: &str, domain: &str) -> Result<()> {
        check(pin, domain, &self.body, &self.signature)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    pub operation: String,
    pub maximum: u8,
    pub expires_unix: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub run_id: Uuid,
    pub resource: Uuid,
    pub epoch: Uuid,
    pub grant_id: Uuid,
    pub governor_policy: String,
    pub policy: Policy,
    pub policy_digest: String,
    pub holder: String,
    pub owner: String,
}
pub(super) fn grant_id(g: &Signed<Grant>) -> Result<String> {
    digest("korg/resource/grant-id/v1", g)
}
pub(super) fn check_grant(g: &Signed<Grant>, pin: &str) -> Result<()> {
    let b = &g.body;
    ensure!(b.owner == pin && b.holder != pin, "owner or role mismatch");
    let holder: [u8; 32] = hex::decode(&b.holder)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid holder"))?;
    ensure!(
        hex::encode(holder) == b.holder && !VerifyingKey::from_bytes(&holder)?.is_weak(),
        "invalid holder"
    );
    ensure!(
        b.policy.maximum == 1 && b.policy.operation == "append" && b.policy.expires_unix > 0,
        "unsupported grant"
    );
    ensure!(
        digest("korg/resource/policy/v1", &b.policy)? == b.policy_digest,
        "wrong policy digest"
    );
    g.verify(pin, GRANT)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Intent {
    pub grant: String,
    pub operation: String,
    pub request_id: Uuid,
    pub value: i32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Item {
    pub transaction: Uuid,
    pub value: i32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Commit {
    pub request: Signed<Intent>,
    pub transaction: Uuid,
    pub authorized_unix: i64,
    pub object_digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Body {
    pub grant: Signed<Grant>,
    pub item: Option<Item>,
    pub consumed: u8,
    pub receipt: Option<Signed<Commit>>,
    /// Number consumed at the instant of revocation; later consumption is invalid.
    pub revoked_at: Option<u8>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    pub object: Body,
    pub closure: Option<Signed<String>>,
}

impl Snapshot {
    pub fn validate(&self, pin: &str) -> Result<()> {
        let b = &self.object;
        check_grant(&b.grant, pin)?;
        ensure!(
            b.revoked_at.is_none_or(|n| n == b.consumed),
            "consumption after revocation"
        );
        match (&b.item, &b.receipt, b.consumed) {
            (None, None, 0) => (),
            (Some(item), Some(r), 1) => {
                r.verify(pin, COMMIT)?;
                let c = &r.body;
                self.check_request(&c.request)?;
                ensure!(
                    time::korg_valid_time(c.authorized_unix, b.grant.body.policy.expires_unix) == 1,
                    "expired decision"
                );
                ensure!(
                    item.transaction == c.transaction
                        && item.value == c.request.body.value
                        && c.object_digest == digest("korg/resource/object/v1", item)?,
                    "effect/receipt mismatch"
                );
            }
            _ => anyhow::bail!("effect, consumption and receipt disagree"),
        }
        if let Some(seal) = &self.closure {
            seal.verify(pin, CLOSED)?;
            ensure!(
                seal.body == digest("korg/resource/final-inventory/v1", b)?,
                "closure mismatch"
            );
        }
        Ok(())
    }
    fn check_request(&self, r: &Signed<Intent>) -> Result<()> {
        let grant = &self.object.grant;
        ensure!(
            r.body.grant == grant_id(grant)? && r.body.operation == grant.body.policy.operation,
            "wrong grant or operation"
        );
        r.verify(&grant.body.holder, INTENT)
    }
    pub fn append(
        &mut self,
        r: Signed<Intent>,
        now: i64,
        key: &SigningKey,
    ) -> Result<Signed<Commit>> {
        self.check_request(&r)?;
        if let Some(previous) = &self.object.receipt {
            ensure!(
                previous.body.request.body == r.body,
                "grant consumed or conflicting retry"
            );
            return Ok(previous.clone());
        }
        ensure!(
            self.closure.is_none() && self.object.revoked_at.is_none(),
            "epoch closed or grant revoked"
        );
        ensure!(
            availability::korg_one_use_available(u64::from(self.object.consumed)) == 1,
            "grant unavailable"
        );
        ensure!(
            time::korg_valid_time(now, self.object.grant.body.policy.expires_unix) == 1,
            "grant expired"
        );
        let item = Item {
            transaction: Uuid::new_v4(),
            value: r.body.value,
        };
        let receipt = Signed::new(
            Commit {
                request: r,
                transaction: item.transaction,
                authorized_unix: now,
                object_digest: digest("korg/resource/object/v1", &item)?,
            },
            key,
            COMMIT,
        )?;
        self.object.item = Some(item);
        self.object.consumed = 1;
        self.object.receipt = Some(receipt.clone());
        Ok(receipt)
    }
    pub fn close(&mut self, key: &SigningKey) -> Result<()> {
        if self.closure.is_none() {
            self.closure = Some(Signed::new(
                digest("korg/resource/final-inventory/v1", &self.object)?,
                key,
                CLOSED,
            )?);
        }
        Ok(())
    }
}
