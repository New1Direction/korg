use super::*;
#[derive(Args)]
pub struct Inputs {
    /// Independently approved exact grant, kept by auditor before delivery to holder
    #[arg(long)]
    expected_grant: PathBuf,
    #[arg(long)]
    trusted_owner: String,
    #[arg(long)]
    inventory: Option<PathBuf>,
    #[arg(long, requires = "trusted_decision_witness")]
    decision_observation: Option<PathBuf>,
    #[arg(long, requires = "decision_observation")]
    trusted_decision_witness: Option<String>,
    /// Auditor-controlled review of writer coverage for this exact closed snapshot
    #[arg(long, requires = "inventory")]
    local_coverage_review: Option<PathBuf>,
    #[arg(long,requires_all=["governor_policy","trusted_signer","trusted_witness"])]
    journal: Option<PathBuf>,
    #[arg(long, requires = "journal")]
    certificate: Option<PathBuf>,
    #[arg(long, requires = "journal")]
    witness_receipt: Option<PathBuf>,
    #[arg(long, requires = "journal")]
    governor_policy: Option<PathBuf>,
    #[arg(long, requires = "journal")]
    trusted_signer: Option<String>,
    #[arg(long, requires = "journal")]
    trusted_witness: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    inventory_id: String,
    writer_inventory: String,
    trusted_path_and_mounts: bool,
    exclusive_writer: bool,
    independent_administration: bool,
    continuous_epoch: bool,
}
pub(super) fn audit(i: Inputs) -> Result<i32> {
    match assess(i) {
        Ok((report, code)) => {
            emit(&report)?;
            Ok(code)
        }
        Err(e) => {
            emit(
                &json!({"status":"invalid_or_unreadable_evidence","reason":e.to_string(),"closed_reconciled_resource_epoch":false}),
            )?;
            Ok(1)
        }
    }
}
fn assess(i: Inputs) -> Result<(Value, i32)> {
    let grant: Signed<Grant> = read_json(&i.expected_grant)?;
    check_grant(&grant, &i.trusted_owner)?;
    let mut contradictions = Vec::new();
    let mut decision = false;
    if let (Some(path), Some(pin)) = (&i.decision_observation, &i.trusted_decision_witness) {
        let expected = grant_id(&grant)?;
        decision = pin != &i.trusted_owner
            && pin != &grant.body.holder
            && Some(pin) != i.trusted_signer.as_ref()
            && read_json::<Signed<String>>(path)
                .is_ok_and(|obs| obs.verify(pin, OBSERVED).is_ok() && obs.body == expected);
        if !decision {
            contradictions.push("invalid independent grant observation");
        }
    }
    let governor_requested = i.journal.is_some();
    let mut governor = Value::Null;
    let mut gov_final = false;
    if let (Some(journal), Some(policy), Some(signer), Some(witness)) = (
        i.journal,
        i.governor_policy,
        i.trusted_signer,
        i.trusted_witness,
    ) {
        if signer == i.trusted_owner
            || witness == i.trusted_owner
            || witness == grant.body.holder
            || signer == grant.body.holder
        {
            contradictions.push("governor and resource roles overlap");
        }
        if i.certificate.is_none() && i.witness_receipt.is_none() {
            governor = json!({"status":"incomplete","reason":"no governor certificate or receipt"});
        } else {
            match audit::assess(
                audit::Inputs {
                    journal,
                    certificate: i.certificate,
                    receipt: i.witness_receipt,
                    run_id: grant.body.run_id,
                    expected_policy: policy,
                    trusted_signer: signer,
                    trusted_witness: witness,
                    artifact: vec![],
                },
                Some(&grant.body.governor_policy),
            ) {
                Ok((report, code)) => {
                    if code == 1 {
                        contradictions.push("contradictory governor evidence");
                    }
                    gov_final = code == 0;
                    governor = report;
                }
                Err(e) => {
                    governor =
                        json!({"status":"invalid_or_unreadable_evidence","reason":e.to_string()});
                    contradictions.push("invalid governor evidence");
                }
            }
        }
    }
    let mut authenticated = false;
    let mut closed = false;
    let mut committed = false;
    let mut covered = false;
    let mut inventory_id = None;
    let mut effect_details = Value::Null;
    let mut inventory_error = None;
    if let Some(path) = i.inventory {
        let verified = read_json::<Signed<Snapshot>>(&path).and_then(|disk| {
            disk.verify(&i.trusted_owner, INVENTORY)?;
            disk.body.validate(&i.trusted_owner)?;
            ensure!(
                disk.body.object.grant == grant,
                "inventory belongs to another approved grant"
            );
            Ok(disk)
        });
        match verified {
            Err(e) => {
                inventory_error = Some(e.to_string());
                contradictions.push("resource inventory verification failed");
            }
            Ok(disk) => {
                authenticated = true;
                closed = disk.body.closure.is_some();
                committed = disk.body.object.item.is_some();
                if let Some(r) = &disk.body.object.receipt {
                    effect_details = json!({"transaction":r.body.transaction,"request_id":r.body.request.body.request_id,"value":r.body.request.body.value,"object_digest":r.body.object_digest});
                }
                let id = digest("korg/resource/inventory-id/v1", &disk)?;
                if let Some(path) = i.local_coverage_review {
                    match read_json::<Review>(&path) {
                        Ok(review) if review.inventory_id == id => {
                            covered = closed
                                && !review.writer_inventory.trim().is_empty()
                                && review.trusted_path_and_mounts
                                && review.exclusive_writer
                                && review.independent_administration
                                && review.continuous_epoch;
                        }
                        _ => contradictions.push("invalid or mismatched local coverage review"),
                    }
                }
                inventory_id = Some(id);
            }
        }
    }
    let reconciled = contradictions.is_empty() && closed && covered;
    let requested_evidence_complete = reconciled && (!governor_requested || gov_final);
    let status = if !contradictions.is_empty() {
        "contradictory_evidence"
    } else if requested_evidence_complete {
        "closed_reconciled_resource_epoch"
    } else {
        "incomplete_evidence"
    };
    Ok((
        json!({
            "status":status,"contradictions":contradictions,"authenticated_resource_inventory":authenticated,
            "inventory_id":inventory_id,"authenticated_governor_history":governor,
            "witnessed_authorization_decision":decision,"decision_scope":"issuance_of_pinned_grant","resource_owner_authorized_grant":true,
            "independently_verified_committed_effect":committed,"authenticated_closure":closed,
            "closed_reconciled_resource_epoch":reconciled,"reconciled_with_witnessed_run":reconciled && gov_final,
            "writer_coverage":if covered{"conditional_on_local_independent_review"}else{"unestablished"},
            "effect":effect_details,"inventory_error":inventory_error,
            "request_admission_without_commit":"unestablished","transport_forwarding":"unestablished",
            "acknowledgement_delivery":"unestablished","execution_host_authorship":"unestablished"
        }),
        if !contradictions.is_empty() {
            1
        } else if requested_evidence_complete {
            0
        } else {
            2
        },
    ))
}
