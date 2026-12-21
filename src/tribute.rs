// Keep settlement and developer payments separate. A failed transfer never rolls
// back a customer payment or allows the original order to be spent a second time.
use super::{O, Res, V, change, field, get, h, json, num, text};
use crate::lnbits::extension::utils_lightning as bolt;

pub fn due(wallet: &str, sats: u64) -> V {
    if sats == 0 {
        return V::Null;
    }
    json!({"status":"due","wallet":wallet,"sats":sats})
}

fn outcome(status: Option<&str>, success: bool, pending: bool) -> &'static str {
    match (status, success, pending) {
        (Some("success"), true, false) => "paid",
        (Some("failed"), false, false) => "failed",
        _ => "reserved",
    }
}

// Only event/owner-context exports invoke this. The grant limits apply even
// when the operator initiated recovery.
pub fn pay(o: &V) -> Res<()> {
    let fee = &o["tribute"];
    if fee["status"] != "due" {
        return Ok(());
    }
    let id = field(o, "id")?;
    let wallet = field(fee, "wallet")?;
    let sats = num(fee, "sats");
    let r = h::pay_lnurl(&h::PayLnurlRequest {
        wallet_id: wallet.into(),
        lnurl: "lnbits@nostr.com".into(),
        amount: sats as f64,
        currency: "sat".into(),
        comment: None,
        description: "LNbits developer tribute".into(),
        max_sat: Some(sats),
        extra: vec![],
        fetch_only: true,
    });
    let invoice = r
        .payment_request
        .filter(|_| r.ok)
        .map(|bolt11| bolt::Bolt11Request { bolt11 });
    let Some(invoice) =
        invoice.filter(|i| bolt::invoice_amount_msat(i).amount_msat == Some(sats * 1000))
    else {
        change(O, id, |row| {
            row["tribute"]["status"] = json!("invoice unavailable");
            Ok(())
        })?;
        return Err(
            "Developer tribute invoice unavailable. Review the wallet grant and retry from management.",
        );
    };
    let hash = bolt::invoice_payment_hash(&invoice).payment_hash;
    let memo = format!("LNbits developer tribute {}", crate::id());
    change(O, id, |row| {
        if &row["tribute"] != fee {
            return Err("Tribute changed");
        }
        row["tribute"]["status"] = json!("reserved");
        row["tribute"]["hash"] = json!(hash);
        row["tribute"]["started"] = json!(crate::now());
        row["tribute"]["memo"] = json!(memo);
        Ok(())
    })?;
    let r = h::pay_invoice(&h::PayInvoiceRequest {
        wallet_id: wallet.into(),
        payment_request: invoice.bolt11,
        max_sat: Some(sats),
        description: memo,
        extra: vec![],
    });
    if !r.ok
        || r.amount_msat != sats * 1000
        || r.payment_hash.as_deref() != Some(&hash)
        || r.checking_id.as_deref().is_none_or(str::is_empty)
    {
        return Err(
            "Developer tribute unconfirmed. Verify the recorded hash before taking action.",
        );
    }
    let status = outcome(r.status.as_deref(), r.success, r.pending);
    change(O, id, |row| {
        row["tribute"]["status"] = json!(status);
        row["tribute"]["checking"] = json!(r.checking_id);
        Ok(())
    })?;
    if status != "paid" {
        return Err("Developer tribute incomplete. Check status in management.");
    }
    Ok(())
}

pub fn reconcile(id: &str) -> Res {
    let o = get(O, id, None)?;
    let fee = &o["tribute"];
    let next = match text(fee, "status") {
        "failed" | "invoice unavailable" => "due",
        "reserved" if text(fee, "checking").is_empty() => {
            crate::debit::confirm(
                field(fee, "wallet")?,
                field(fee, "hash")?,
                num(fee, "sats") * 1000,
                fee,
            )?;
            "paid"
        }
        "reserved" => {
            let hash = field(fee, "hash")?;
            let checking = field(fee, "checking")?;
            let r = h::refresh_payment(&h::RefreshPaymentRequest {
                wallet_id: field(fee, "wallet")?.into(),
                checking_id: checking.into(),
            });
            if r.payment_hash != hash
                || r.amount_msat != num(fee, "sats") * 1000
                || r.checking_id != checking
            {
                return Err("Tribute identity mismatch");
            }
            outcome(Some(&r.status), r.success, r.pending)
        }
        _ => return Err("No retryable tribute"),
    };
    change(O, id, |row| {
        if &row["tribute"] != fee {
            return Err("Tribute changed");
        }
        if next == "due" {
            row["tribute"] = due(field(fee, "wallet")?, num(fee, "sats"));
        } else {
            row["tribute"]["status"] = json!(next);
        }
        Ok(())
    })?;
    Ok(json!({"status":next,"checkReceipt":if next=="due" {Some(id)} else {None}}))
}

#[test]
fn uncertain_or_inconsistent_transfers_stay_reserved() {
    assert_eq!(outcome(None, false, false), "reserved");
    assert_eq!(outcome(Some("success"), true, true), "reserved");
    assert_eq!(outcome(Some("failed"), true, false), "reserved");
    assert_eq!(outcome(Some("failed"), false, false), "failed");
    assert_eq!(outcome(Some("success"), true, false), "paid");
    assert!(due("wallet", 0).is_null());
}
