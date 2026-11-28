"""Typed, closed-world inference rules for the v1 research profile."""

import hashlib
import json
from pathlib import Path

PROFILE_SHA256 = "a4945ed252543651f58226979625a8653052e797a6206c98054e32adbbfbc611"
HERE = Path(__file__).resolve().parent
LEAVES = {
    "cryptographic": {
        "history",
        "terminal",
        "issuance",
        "open_effect",
        "final_effect",
        "closure",
    },
    "mathematical": {"expiry_proof", "available_proof", "affine"},
    "identity": {"policy_agreement", "image", "agreement", "checkpoint_agreement"},
    "observation": {"path", "probes"},
    "unestablished": {"admins", "writers", "continuity", "clock", "storage", "loaded"},
}
RULES = {
    "run_effect": (
        "refinement",
        "all",
        {"checkpoint_agreement", "policy_agreement", "issuance"},
    ),
    "holder_authorship": ("refinement", "all", {"request_effect"}),
    "request_effect": ("cryptographic", "any", {"open_effect", "final_effect"}),
    "binary_claim": ("refinement", "all", {"available_proof", "image"}),
    "complete": (
        "refinement",
        "all",
        {
            "open_effect",
            "final_effect",
            "agreement",
            "closure",
            "writers",
            "continuity",
            "admins",
        },
    ),
    "utc_authorization": ("refinement", "all", {"request_effect", "clock"}),
    "durable": ("refinement", "all", {"request_effect", "storage", "affine"}),
}
GUARDS = {
    "policy_agreement": {"history", "request_effect"},
    "agreement": {"open_effect", "closure"},
    "checkpoint_agreement": {"history", "terminal"},
}
POSITIVE = {"accepted", "conditional"}


def evaluate(graph, observations, withdrawn=()):
    if graph["format"] != "korg.assurance-graph/v1":
        raise ValueError("unsupported graph version")
    nodes = graph["claims"]
    known = set(RULES).union(*LEAVES.values())
    if set(nodes) != known or set(observations) - known:
        raise ValueError("unknown or omitted profile claim")
    assumptions = {a for n in nodes.values() for a in n["assumptions"]}
    if set(withdrawn) - assumptions:
        raise ValueError("unknown assumption withdrawal")
    results, active = {}, set()
    props = json.loads((HERE / "schema.json").read_bytes())["properties"]["claims"][
        "additionalProperties"
    ]["properties"]

    def visit(key):
        if key in active:
            raise ValueError("cyclic dependency at " + key)
        if key in results:
            return results[key]["verdict"]
        active.add(key)
        node = nodes[key]
        if set(node) != set(props):
            raise ValueError("invalid claim fields: " + key)
        for field, spec in props.items():
            v = node[field]
            if spec.get("type") == "array":
                if (
                    not isinstance(v, list)
                    or not all(isinstance(s, str) and s for s in v)
                    or len(set(v)) != len(v)
                    or len(v) < spec.get("minItems", 0)
                ):
                    raise ValueError("invalid " + field)
            elif (
                not isinstance(v, str)
                or not v
                or ("enum" in spec and v not in spec["enum"])
            ):
                raise ValueError("invalid " + field)
        deps = node["dependencies"]
        if set(deps) - known:
            raise ValueError("unknown dependency for " + key)
        values = [visit(dep) for dep in deps]
        kind, rule = node["kind"], node["rule"]
        reason = ""
        if key in RULES:
            if (kind, rule, set(deps)) != RULES[key] or key in observations:
                raise ValueError("unsupported inference for " + key)
            if rule == "any":
                status = (
                    "accepted"
                    if "accepted" in values
                    else "conditional"
                    if "conditional" in values
                    else "contradicted"
                    if all(v == "contradicted" for v in values)
                    else "unestablished"
                )
            else:
                status = (
                    "contradicted"
                    if "contradicted" in values
                    else "unestablished"
                    if "unestablished" in values
                    else "conditional"
                )
            reason = ", ".join(f"{dep}={v}" for dep, v in zip(deps, values))
        else:
            if (
                set(deps) != GUARDS.get(key, set())
                or rule != "leaf"
                or key not in LEAVES.get(kind, set())
            ):
                raise ValueError("unsupported evidence type for " + key)
            status, reason = observations.get(key, ("unestablished", node["residual"]))
            if status not in {"accepted", "contradicted", "unestablished"} or (
                kind == "unestablished" and key in observations
            ):
                raise ValueError("unsupported direct evidence for " + key)
            if values and not all(v in POSITIVE for v in values):
                status = "unestablished"
                reason = "requires authenticated inputs: " + ", ".join(
                    f"{d}={v}" for d, v in zip(deps, values)
                )
        revoked = sorted(set(node["assumptions"]).intersection(withdrawn))
        if revoked:
            status, reason = (
                "unestablished",
                "withdrawn: "
                + ", ".join(revoked)
                + "; prior assessment: "
                + str(reason),
            )
        results[key] = {**node, "verdict": status, "reason": reason}
        active.remove(key)
        return status

    for key in nodes:
        visit(key)
    # The reviewed subject, temporal scope and assumptions are part of each rule.
    # Schema validation alone cannot detect broadening their human meaning.
    encoded = json.dumps(graph, sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(encoded).hexdigest() != PROFILE_SHA256:
        raise ValueError("unregistered claim scope or assumptions")
    return results
