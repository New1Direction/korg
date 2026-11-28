use super::*;
use std::io::{BufRead, BufReader};
#[derive(Args)]
pub struct Inputs {
    #[arg(long)]
    pub(super) journal: PathBuf,
    #[arg(long)]
    pub(super) certificate: Option<PathBuf>,
    /// Obtain this independently from the witness
    #[arg(long)]
    pub(super) receipt: Option<PathBuf>,
    #[arg(long)]
    pub(super) run_id: Uuid,
    #[arg(long)]
    pub(super) expected_policy: PathBuf,
    #[arg(long)]
    pub(super) trusted_signer: String,
    #[arg(long)]
    pub(super) trusted_witness: String,
    /// Optional ciphertexts to match against signed commitments
    #[arg(long)]
    pub(super) artifact: Vec<PathBuf>,
}
pub(super) fn run(i: Inputs) -> Result<i32> {
    let (report, code) = assess(i, None)?;
    emit(&report)?;
    Ok(code)
}
pub(super) fn assess(i: Inputs, bound_policy: Option<&str>) -> Result<(Value, i32)> {
    let local: Option<Cert> = i.certificate.as_deref().map(read_json).transpose()?;
    let receipt: Option<Receipt> = i.receipt.as_deref().map(read_json).transpose()?;
    let c = local
        .as_ref()
        .or_else(|| receipt.as_ref().map(|r| &r.certificate))
        .context("supply a certificate or witness receipt")?;
    let h = &c.header;
    let expected: Value = read_json(&i.expected_policy)?;
    let authenticity = verify_cert(c, &i.trusted_signer).is_ok();
    let identity = h.context.run_id == i.run_id;
    let policy = bound_policy.is_none_or(|d| h.context.policy == d)
        && h.context.policy == policy_hash(&expected)?
        && expected["governor_version"] == h.context.governor_version;
    let roles = h.context.witness == i.trusted_witness && i.trusted_signer != i.trusted_witness;
    let witness = receipt.as_ref().is_some_and(|r| {
        roles
            && verify_receipt(r, &i.trusted_witness).is_ok()
            && verify_cert(&r.certificate, &i.trusted_signer).is_ok()
            && r.certificate.header.context == h.context
    });
    let same = receipt.as_ref().is_some_and(|r| r.certificate == *c);
    let mut tip = GENESIS.to_owned();
    let mut n = 0;
    let mut stopped = false;
    let mut valid = true;
    let mut checkpoint = false;
    let mut prefix_count = 0;
    let mut reader = BufReader::new(File::open(i.journal)?);
    let mut line = Vec::new();
    let mut receipt_matches_row = false;
    loop {
        line.clear();
        if (&mut reader)
            .take(MAX_WIRE + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        let row: Value = match wire::decode(&line) {
            Ok(r) => r,
            Err(_) => {
                valid = false;
                break;
            }
        };
        if stopped || row_valid(&row, n + 1, &tip, &h.context).is_err() {
            valid = false;
            break;
        }
        n += 1;
        tip = row["entry_hash"].as_str().unwrap().into();
        stopped = row["kind"] == "exit";
        if n == h.count {
            checkpoint = tip == h.tip && end_valid(&row, h.termination.as_ref()).is_ok();
        }
        if let Some(r) = &receipt {
            let rh = &r.certificate.header;
            if rh.count == n && rh.tip == tip && end_valid(&row, rh.termination.as_ref()).is_ok() {
                receipt_matches_row = true;
                if witness && identity && policy {
                    prefix_count = n;
                }
            }
        }
    }
    let integrity = valid && n > 0;
    let artifacts = i
        .artifact
        .iter()
        .map(|p| artifact::commit(p))
        .collect::<Result<Vec<_>>>()?;
    let matched = artifacts.iter().all(|v| h.context.artifacts.contains(v));
    let coverage = integrity && n == h.count && checkpoint;
    let finalized = h.termination.is_some();
    let complete = coverage && matched && finalized && same && witness;
    let prefix = prefix_count > 0;
    let conflict = receipt.as_ref().is_some_and(|r| {
        !witness
            || (!same && r.certificate.header.count >= h.count)
            || (r.certificate.header.count <= n && !receipt_matches_row)
    });
    let invalid = !authenticity
        || !identity
        || !policy
        || !roles
        || !integrity
        || !matched
        || conflict
        || (n >= h.count && !checkpoint)
        || (n > h.count && finalized);
    let status = if invalid {
        "invalid"
    } else if complete && finalized && same && prefix {
        if h.termination.as_ref().unwrap().reason == "interrupted" {
            "witnessed_interruption"
        } else {
            "witnessed_final"
        }
    } else if prefix {
        "verified_prefix"
    } else {
        "incomplete"
    };
    let report = json!({
        "status":status,
        "roles_match":roles,
        "artifacts_match":matched,
        "receipt_conflict":conflict,
        "at_or_past_checkpoint":n>=h.count,
        "checkpoint_matches":checkpoint,
        "beyond_checkpoint":n>h.count,
        "authenticity":authenticity,
        "journal_integrity":integrity,
        "policy_binding":policy,
        "run_identity_binding":identity,
        "witness_consistency":witness && !conflict,
        "journal_covers_certificate":coverage,
            "evidence_completeness":complete,
        "finalization_claim":finalized,
        "same_checkpoint":same,
        "verified_prefix":prefix,
        "verified_prefix_count":prefix_count,
        "journal_rows_checked":n,
        "certificate_count":h.count,
        "termination_claim":h.termination,
        "artifact_commitments":h.context.artifacts,
        "ciphertexts_checked":artifacts.len(),
        "assumptions":["independent key pins and receipt retrieval","honest supervisor during observation","honest durable witness","OS isolation"],
        "unestablished":["actual execution under a compromised supervisor","unobserved actions","offline receipt freshness"]
    });
    Ok((
        report,
        match status {
            "invalid" => 1,
            "witnessed_final" | "witnessed_interruption" => 0,
            _ => 2,
        },
    ))
}
