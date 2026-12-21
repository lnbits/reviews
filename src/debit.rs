// A refresh by hash can return an incoming payment and reports an unsigned
// amount. Only accept an unreferenced debit from the owner's outgoing history.
use super::{APP, Res, V, field, h, num};

pub fn confirm(wallet: &str, hash: &str, msat: u64, attempt: &V) -> Res<()> {
    let memo = field(attempt, "memo")?;
    let started = u32::try_from(num(attempt, "started"))
        .ok()
        .filter(|t| *t > 0)
        .ok_or("Missing attempt time. Check the wallet manually.")?;
    let mut request = h::ListPaymentsRequest {
        wallet_id: wallet.into(),
        limit: Some(100),
        cursor: None,
        from: Some(started.saturating_sub(1)),
        to: Some(started.saturating_add(301)),
        direction: Some("outgoing".into()),
        tag: Some(APP.into()),
        status: None,
    };
    // Bound the search within the host's default wallet call budget. Failure
    // to find a matching debit can never authorize another payment.
    for _ in 0..10 {
        let page = h::list_payments(&request);
        if let Some(p) = page
            .items
            .iter()
            .find(|p| matches(p, hash, msat, memo, started))
        {
            return match p.status.as_str() {
                "success" => Ok(()),
                "pending" => {
                    // This may update history. Verify direction again next time.
                    h::refresh_payment(&h::RefreshPaymentRequest {
                        wallet_id: wallet.into(),
                        checking_id: hash.into(),
                    });
                    Err("Payment status refreshed. Check outgoing history again.")
                }
                _ => Err("Debit unconfirmed. Verify the wallet manually. Do not retry."),
            };
        }
        let Some(cursor) = page.next_cursor else {
            break;
        };
        request.cursor = Some(cursor);
    }
    Err("No matching outgoing debit. Check the wallet manually. Do not retry.")
}

fn matches(p: &h::WalletPaymentSummary, hash: &str, msat: u64, memo: &str, started: u32) -> bool {
    p.payment_hash == hash
        && p.tag.as_deref() == Some(APP)
        && p.amount_msat < 0
        && p.amount_msat.unsigned_abs() == msat
        && p.memo.as_deref() == Some(memo)
        && (started..=started.saturating_add(300)).contains(&p.timestamp)
}

#[test]
fn debit_must_match_the_reserved_attempt() {
    let mut p = h::WalletPaymentSummary {
        payment_hash: "hash".into(),
        amount_msat: -2000,
        fee_msat: 0,
        status: "success".into(),
        timestamp: 100,
        memo: Some("attempt".into()),
        tag: Some(APP.into()),
    };
    assert!(matches(&p, "hash", 2000, "attempt", 100));
    assert!(!matches(&p, "other", 2000, "attempt", 100));
    assert!(!matches(&p, "hash", 1000, "attempt", 100));
    assert!(!matches(&p, "hash", 2000, "older attempt", 100));
    assert!(!matches(&p, "hash", 2000, "attempt", 101));
    p.timestamp = 401;
    assert!(!matches(&p, "hash", 2000, "attempt", 100));
    p.timestamp = 100;
    p.amount_msat = 2000;
    assert!(!matches(&p, "hash", 2000, "attempt", 100));
    p.amount_msat = -2000;
    p.tag = None;
    assert!(!matches(&p, "hash", 2000, "attempt", 100));
}
