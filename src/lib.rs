use lnbits::extension::host as h;
use serde_json::{Value as V, json};
wit_bindgen::generate!({path:"wasm/reviews.wit",world:"reviews", generate_all});
type Res<T = V> = Result<T, &'static str>;
const APP: &str = "reviews";
const E: &str = "entries";
const O: &str = "orders";
fn id() -> String {
    h::random_id(&h::RandomIdRequest { prefix: "r".into() }).id
}
fn now() -> u64 {
    h::now().timestamp
}
fn text<'a>(v: &'a V, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("").trim()
}
fn field<'a>(v: &'a V, k: &str) -> Res<&'a str> {
    let t = text(v, k);
    if t.is_empty() || t.len() > 2000 {
        return Err("Missing or invalid field");
    }
    Ok(t)
}
fn num(v: &V, k: &str) -> u64 {
    v[k].as_u64()
        .or_else(|| text(v, k).parse().ok())
        .unwrap_or_default()
}
#[cfg(test)]
fn bounded(v: &V, k: &str, max: u64) -> Res<u64> {
    let n = num(v, k);
    if n == 0 || n > max {
        Err("Amount out of range")
    } else {
        Ok(n)
    }
}
fn tx<T>(f: impl FnOnce(&str) -> Res<T>) -> Res<T> {
    let t = h::storage_start_transaction();
    match f(&t.tx_id) {
        Ok(x) if h::storage_commit_transaction(&t).ok => Ok(x),
        Ok(_) => Err("Commit uncertain"),
        Err(e) => {
            h::storage_rollback_transaction(&t);
            Err(e)
        }
    }
}
fn decode(row: &V) -> Res {
    serde_json::from_str(text(row, "data_json")).map_err(|_| "Invalid record")
}
fn get(table: &str, key: &str, t: Option<&str>) -> Res {
    if key.is_empty() || key.len() > 128 {
        return Err("Invalid ID");
    }
    let r = h::storage_get(&h::StorageGetRequest {
        table: table.into(),
        id: key.into(),
        tx_id: t.map(Into::into),
    });
    decode(&serde_json::from_str(&r.data_json.ok_or("Not found")?).map_err(|_| "Invalid row")?)
}
fn put(table: &str, v: &V, t: Option<&str>) -> Res<()> {
    let mut row = json!({"id":field(v,"id")?,"parent":text(v,"parent"),"data_json":v.to_string()});
    if table == O || table == E {
        row["wallet"] = json!(text(v, "wallet"));
        row["provider"] = json!(text(v, "provider"));
    }
    if table == O {
        row["sort_key"] = json!(format!("{:020}-{}", num(v, "created"), field(v, "id")?));
        row["state"] = v["status"].clone();
        let d = &v["details"];
        row["category"] = json!(text(d, "tag"));
        row["reviewer"] = json!(text(d, "name"));
        row["name_key"] = json!(format!(
            "{}-{}",
            text(d, "name").to_lowercase(),
            field(v, "id")?
        ));
        row["comment"] = json!(text(d, "comment"));
    }
    if !h::storage_set(&h::StorageSetRequest {
        table: table.into(),
        data_json: row.to_string(),
        tx_id: t.map(Into::into),
    })
    .ok
    {
        return Err("Storage failed");
    }
    Ok(())
}
fn change(table: &str, key: &str, f: impl FnOnce(&mut V) -> Res<()>) -> Res {
    tx(|t| {
        let mut v = get(table, key, Some(t))?;
        f(&mut v)?;
        put(table, &v, Some(t))?;
        Ok(v)
    })
}
fn rows(table: &str, filter: V, offset: u32) -> Res<Vec<V>> {
    let r = h::storage_get_paginated(&h::StoragePaginatedRequest {
        table: table.into(),
        filters_json: filter.to_string(),
        search: String::new(),
        search_fields: vec![],
        sort_by: if table == O { "sort_key" } else { "id" }.into(),
        descending: table == O,
        limit: 25,
        offset,
        tx_id: None,
    });
    let page: Vec<V> = serde_json::from_str(&r.rows_json).map_err(|_| "Invalid list")?;
    page.iter().map(decode).collect()
}
fn wallet_list() -> Vec<V> {
    h::list_user_wallets(&h::WalletsRequest {
        wallet_type: Some("lightning".into()),
    })
    .wallets
    .into_iter()
    .map(|w| json!({"id":w.id,"name":w.name,"type":w.wallet_type,"ready":w.receiving_ready}))
    .collect()
}
fn owner_view(mut v: V) -> V {
    for k in ["challenge", "pr"] {
        v.as_object_mut().unwrap().remove(k);
    }
    v
}
fn dashboard(v: V) -> Res {
    let offset = num(&v, "offset").min(1_000_000) as u32;
    let entries: Vec<_> = rows(E, json!({}), offset)?
        .into_iter()
        .map(owner_view)
        .collect();
    let mut filters = json!({});
    if !text(&v, "tag").is_empty() {
        filters["category"] = v["tag"].clone();
    }
    let page = h::storage_get_paginated(&h::StoragePaginatedRequest {
        table: O.into(),
        filters_json: filters.to_string(),
        search: text(&v, "search").chars().take(100).collect(),
        search_fields: vec!["reviewer".into(), "comment".into()],
        sort_by: if v["sortby"] == "name" {
            "name_key"
        } else {
            "sort_key"
        }
        .into(),
        descending: v["direction"] != "asc",
        limit: 25,
        offset,
        tx_id: None,
    });
    let items: Vec<V> = serde_json::from_str(&page.rows_json).map_err(|_| "Invalid list")?;
    let orders = items
        .iter()
        .map(|row| decode(row).map(owner_view))
        .collect::<Res<Vec<_>>>()?;
    Ok(json!({"entries":entries,"orders":orders,"wallets":wallet_list()}))
}
fn manage(v: V) -> Res {
    match text(&v, "action") {
        "create" => {
            let origin = field(&v, "origin")?;
            let url = url::Url::parse(origin).map_err(|_| "Invalid origin")?;
            if url.origin().ascii_serialization() != origin
                || !(url.scheme() == "https"
                    || url.scheme() == "http"
                        && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
            {
                return Err("Use the LNbits HTTPS origin");
            }
            let wallet = text(&v, "wallet");
            if !wallet_list().iter().any(|w| w["id"] == wallet) {
                return Err("Select an owned wallet");
            }
            let mut e = json!({"id":id(),"origin":origin,"title":field(&v,"title")?,"description":text(&v,"description"),"wallet":wallet,"active":true,"created":now()});
            configure(&mut e, &v)?;
            put(E, &e, None)?;
            Ok(owner_view(e))
        }
        "edit" => {
            let key = field(&v, "id")?;
            let mut e = get(E, key, None)?;
            if v.get("wallet").is_some() {
                let wallet = field(&v, "wallet")?;
                if !wallet_list().iter().any(|w| w["id"] == wallet) {
                    return Err("Select an owned wallet");
                }
                e["wallet"] = json!(wallet);
            }
            e["title"] = json!(field(&v, "title")?);
            e["description"] = json!(text(&v, "description"));
            configure(&mut e, &v)?;
            // Wallet and provider lookups must run outside a storage transaction.
            // Every export uses the shared per-owner lock.
            put(E, &e, None)?;
            Ok(owner_view(e))
        }
        "refresh" => {
            let key = field(&v, "order")?;
            let o = get(O, key, None)?;
            if o["status"] != "pending" {
                return Err("No pending invoice");
            }
            let status = h::refresh_payment(&h::RefreshPaymentRequest {
                wallet_id: field(&o, "wallet")?.into(),
                checking_id: field(&o, "hash")?.into(),
            });
            if status.payment_hash != o["hash"] || status.amount_msat != num(&o, "msat") {
                return Err("Invoice identity mismatch");
            }
            // Follow up via the source-bound public receipt for settlement.
            Ok(json!({"status":status.status,"checkReceipt":key}))
        }
        "tribute" => tribute::reconcile(field(&v, "order")?),
        "toggle" => Ok(owner_view(change(E, field(&v, "id")?, |e| {
            e["active"] = json!(e["active"] != true);
            Ok(())
        })?)),
        _ => admin(v),
    }
}
fn active(key: &str) -> Res {
    let e = get(E, key, None)?;
    if e["active"] != true {
        return Err("Disabled");
    }
    Ok(e)
}
fn public(e: &V) -> V {
    let mut out = json!({});
    for k in ["title", "description", "amount", "tags", "limit"] {
        if !e[k].is_null() {
            out[k] = e[k].clone()
        }
    }
    out
}
struct Port;
fn run(raw: String, f: fn(V) -> Res, lnurl: bool) -> String {
    let result = serde_json::from_str(&raw)
        .map_err(|_| "Invalid JSON")
        .and_then(f);
    let (status, body) = match result {
        Ok(x) => (200, x),
        Err(reason) if lnurl => (200, json!({"status":"ERROR","reason":reason})),
        Err(reason) => (400, json!({"detail":reason})),
    };
    json!({"status":status,"headers":{"cache-control":"private, no-store"},"body":body}).to_string()
}
mod debit;
mod tribute;
impl Guest for Port {
    fn manifest(raw: String) -> String {
        let v: V = serde_json::from_str(&raw).unwrap_or_default();
        let Ok(e) = active(text(&v, "id")) else {
            return "{}".into();
        };
        json!({"name":e["title"],"description":e["description"],"theme_color":"#1F2234","icons":[{"src":format!("/ext-assets/{APP}/assets/icon.png"),"sizes":"128x128"}]}).to_string()
    }
    fn manage(s: String) -> String {
        run(s, manage, false)
    }
    fn dashboard(s: String) -> String {
        run(s, dashboard, false)
    }
    fn show(s: String) -> String {
        run(s, show, false)
    }
    fn submit(s: String) -> String {
        run(s, submit, false)
    }
    fn receipt(s: String) -> String {
        run(s, receipt, false)
    }
    fn settle(s: String) -> String {
        run(s, settle, false)
    }
}
export!(Port);
#[test]
fn public_data_omits_keys() {
    let row = json!({"title":"shop","secret":"redact","k1":"redact","wallet":"redact","access":"redact","privateKey":"redact"});
    assert_eq!(public(&row), json!({"title":"shop"}));
}
#[test]
fn rejects_bad_amounts() {
    for x in [
        json!({"n":-1}),
        json!({"n":0}),
        json!({"n":"NaN"}),
        json!({"n":101}),
    ] {
        assert!(bounded(&x, "n", 100).is_err())
    }
    assert_eq!(bounded(&json!({"n":"100"}), "n", 100), Ok(100));
}

fn configure(e: &mut V, v: &V) -> Res<()> {
    if text(e, "title").len() > 100 || text(e, "description").len() > 2000 {
        return Err("Title or description too long");
    }
    let cost = v["amount"]
        .as_u64()
        .filter(|n| *n <= 1000000000)
        .ok_or("Invalid price")?;
    e["amount"] = json!(cost);
    e["limit"] = json!(v["limit"].as_u64().unwrap_or_default().min(3000));
    let tags = checked_tags(text(v, "tags").split(','))?;
    e["tags"] = json!(tags);
    Ok(())
}

fn checked_tags<'a>(
    tags: impl Iterator<Item = &'a str>,
) -> Res<std::collections::BTreeSet<&'a str>> {
    let tags = tags
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<std::collections::BTreeSet<_>>();
    if tags.is_empty()
        || tags.len() > 512
        || tags
            .iter()
            .any(|t| t.len() > 80 || t.contains(',') || t.chars().any(char::is_control))
    {
        return Err("Use 1–512 tags up to 80 bytes each");
    }
    Ok(tags)
}
fn admin(v: V) -> Res {
    let key = field(&v, "id")?;
    if v["action"] == "remove" {
        return tx(|t| {
            let mut e = get(E, key, Some(t))?;
            let mut o = get(O, field(&v, "order")?, Some(t))?;
            if o["parent"] != key || o["status"] != "paid" {
                return Err("Review unavailable");
            }
            update_stats(&mut e, &o["details"], false)?;
            o["details"] = V::Null;
            o["status"] = json!("removed");
            put(E, &e, Some(t))?;
            put(O, &o, Some(t))?;
            Ok(json!({"removed":true}))
        });
    }
    if v["action"] != "sync" {
        return Err("Unsupported action");
    }
    let current = get(E, key, None)?;
    let catalog = request(
        "https://raw.githubusercontent.com/lnbits/lnbits-extensions/refs/heads/main/extensions.json",
        None,
    )?;
    let incoming = checked_tags(
        catalog["extensions"]
            .as_array()
            .ok_or("Missing extensions")?
            .iter()
            .filter_map(|x| x["id"].as_str()),
    )?;
    let tags = checked_tags(
        current["tags"]
            .as_array()
            .ok_or("Invalid tags")?
            .iter()
            .filter_map(V::as_str)
            .chain(incoming.iter().copied()),
    )?;
    change(E, key, |e| {
        e["tags"] = json!(tags);
        Ok(())
    })
}

// Only approved reviews contribute to persistent totals. Page boundaries,
// text filters and users removing an old tag must not change its average.
fn update_stats(e: &mut V, d: &V, add: bool) -> Res<()> {
    let key = field(d, "tag")?;
    let rating = num(d, "rating");
    let total = &e["stats"][key];
    let (n, sum) = (num(total, "count"), num(total, "sum"));
    e["stats"][key] = if add {
        json!({"count":n+1,"sum":sum+rating})
    } else {
        if n == 0 || sum < rating {
            return Err("Inconsistent totals");
        }
        json!({"count":n-1,"sum":sum-rating})
    };
    Ok(())
}
fn stats(e: &V, tag: &str) -> Res {
    let mut groups = Vec::new();
    let mut total = 0;
    let mut sum = 0;
    // Historical categories may have been retired for new submissions.
    if let Some(all) = e["stats"].as_object() {
        for (key, value) in all {
            if tag.is_empty() || key == tag {
                total += num(value, "count");
                sum += num(value, "sum");
            }
        }
    }
    for key in e["tags"]
        .as_array()
        .ok_or("Invalid tags")?
        .iter()
        .filter_map(V::as_str)
    {
        let group = &e["stats"][key];
        let count = num(group, "count");
        let points = num(group, "sum");
        groups.push(json!({"tag":key,"count":count,"average":points as f64/count.max(1) as f64}));
    }
    groups.sort_by_key(|x| std::cmp::Reverse(num(x, "count")));
    Ok(json!({"groups":groups,"count":total,"average":sum as f64/total.max(1) as f64}))
}
fn show(v: V) -> Res {
    let e = active(field(&v, "id")?)?;
    let tag = text(&v, "tag");
    let mut filter = json!({"parent":e["id"],"state":"paid"});
    if !tag.is_empty() {
        if !e["tags"]
            .as_array()
            .is_some_and(|tags| tags.contains(&v["tag"]))
        {
            return Err("Unknown tag");
        }
        filter["category"] = json!(tag);
    }
    if !text(&v, "name").is_empty() {
        filter["reviewer"] = v["name"].clone();
    }
    let page = h::storage_get_paginated(&h::StoragePaginatedRequest {
        table: O.into(),
        filters_json: filter.to_string(),
        search: text(&v, "search").chars().take(100).collect(),
        search_fields: vec!["reviewer".into(), "comment".into()],
        sort_by: if v["sortby"] == "name" {
            "name_key"
        } else {
            "sort_key"
        }
        .into(),
        descending: v["direction"] != "asc",
        limit: match num(&v, "limit") {
            0 => 10,
            n => n.min(50) as u32,
        },
        offset: num(&v, "offset").min(1_000_000) as u32,
        tx_id: None,
    });
    let rows: Vec<V> = serde_json::from_str(&page.rows_json).map_err(|_| "Invalid list")?;
    let reviews = rows
        .iter()
        .map(|row| {
            let o = decode(row)?;
            let mut d = o["details"].clone();
            d["created"] = o["created"].clone();
            Ok(d)
        })
        .collect::<Res<Vec<_>>>()?;
    let mut result = public(&e);
    let summary = stats(&e, tag)?;
    result["stats"] = summary["groups"].clone();
    result["average"] = summary["average"].clone();
    result["count"] = summary["count"].clone();
    result["total"] = json!(page.total);
    result["reviews"] = json!(reviews);
    Ok(result)
}
fn details(e: &V, v: &V) -> Res {
    let rating = v["rating"]
        .as_u64()
        .filter(|n| *n <= 1000)
        .ok_or("Rating must be 0 to 1000")?;
    let comment = text(v, "comment");
    let limit = num(e, "limit");
    if text(v, "name").len() > 100 {
        return Err("Name too long");
    }
    if comment.chars().count() > 3000 || limit > 0 && comment.chars().count() as u64 > limit {
        return Err("Review too long");
    }
    if !e["tags"]
        .as_array()
        .is_some_and(|tags| tags.contains(&v["tag"]))
    {
        return Err("Unknown tag");
    }
    Ok(json!({"name":text(v,"name"),"comment":comment,"rating":rating,"tag":v["tag"]}))
}
fn submit(v: V) -> Res {
    let e = active(field(&v, "id")?)?;
    if v.get("expected").is_some() && v["expected"] != e["amount"] {
        return Err("The review price changed. Reload the page before submitting.");
    }
    let data = details(&e, &v)?;
    if num(&e, "amount") == 0 {
        let o = json!({"id":id(),"parent":e["id"],"title":e["title"],"amount":0,"status":"paid","created":now(),"details":data});
        tx(|t| {
            let mut current = get(E, field(&e, "id")?, Some(t))?;
            update_stats(&mut current, &o["details"], true)?;
            put(E, &current, Some(t))?;
            put(O, &o, Some(t))
        })?;
        return Ok(json!({"published":true}));
    }
    order(&e, num(&e, "amount"), data)
}
fn after(_: &V, o: &V) -> Res<()> {
    tribute::pay(o)
}

#[test]
fn tagged_totals_survive_filtering_and_moderation() {
    let mut e = json!({"tags":["alpha","beta"]});
    let first = json!({"tag":"alpha","rating":1000});
    update_stats(&mut e, &first, true).unwrap();
    update_stats(&mut e, &json!({"tag":"alpha","rating":800}), true).unwrap();
    update_stats(&mut e, &json!({"tag":"beta","rating":0}), true).unwrap();
    assert_eq!(stats(&e, "alpha").unwrap()["average"], 900.0);
    assert_eq!(stats(&e, "").unwrap()["average"], 600.0);
    update_stats(&mut e, &first, false).unwrap();
    assert_eq!(stats(&e, "alpha").unwrap()["average"], 800.0);
    assert_eq!(stats(&e, "").unwrap()["count"], 2);
    assert!(update_stats(&mut e, &first, false).is_err());
}
#[test]
fn tags_are_unique_and_trimmed() {
    let tags = checked_tags(" xyz , xyz, abc ".split(',')).unwrap();
    assert_eq!(tags.into_iter().collect::<Vec<_>>(), ["abc", "xyz"]);
    assert!(checked_tags("  ,  ".split(',')).is_err());
}
#[test]
fn enforces_word_limit_and_score() {
    let e = json!({"tags":["abc"],"limit":1});
    assert!(details(&e, &json!({"rating":1001,"tag":"abc"})).is_err());
    assert!(details(&e, &json!({"rating":0,"comment":"two words","tag":"abc"})).is_err());
    assert!(details(&e, &json!({"rating":999,"tag":"abc"})).is_ok())
}

fn order(e: &V, amount: u64, details: V) -> Res {
    if amount == 0 || amount > 2_100_000_000_000_000 {
        return Err("Invalid invoice amount");
    }
    let mut o = json!({"id":id(),"parent":e["id"],"wallet":e["wallet"],"title":e["title"],"currency":e["currency"],"origin":e["origin"],"provider":text(e,"provider"),"amount":amount,"msat":amount*1000,"created":now(),"status":"issuing","details":details});
    reserve(e, &o)?;
    let source_id = field(&o, "id")?.to_owned();
    let memo = field(e, "title")?.to_owned();
    let (hash, pr, msat) = {
        let inv = h::create_invoice_public(&h::InvoicePublicRequest {
            source_id: source_id.clone(),
            amount: amount as f64,
            currency: "sat".into(),
            memo,
            extra: vec![],
            description_hash: None,
            unhashed_description: None,
        });
        (inv.payment_hash, inv.payment_request, amount * 1000)
    };
    if hash.is_empty() || pr.is_empty() || msat == 0 {
        return Err("Invoice binding unavailable");
    }
    o["hash"] = json!(hash);
    o["pr"] = json!(pr);
    o["msat"] = json!(msat);
    o["status"] = json!("pending");
    change(O, &source_id, |r| {
        if r["status"] != "issuing" {
            return Err("Invoice changed");
        }
        *r = o.clone();
        Ok(())
    })?;
    Ok(
        json!({"id":source_id,"pr":pr,"amount":amount,"routes":[],"successAction":{"tag":"url","description":"View receipt","url":format!("{}/ext/{APP}/r/{source_id}",text(e,"origin"))}}),
    )
}
fn matches(o: &V, event: &V) -> bool {
    event["status"] == "success"
        && event["pending"] == false
        && event["extension"] == APP
        && event["walletId"] == o["wallet"]
        && event["paymentHash"] == o["hash"]
        && event["amount"] == o["msat"]
        && event["extra"]["source_id"] == o["id"]
        && num(o, "msat") > 0
        && !text(o, "hash").is_empty()
}
fn settle(event: V) -> Res {
    let key = field(&event["extra"], "source_id")?;
    let o = get(O, key, None)?;
    if !matches(&o, &event) {
        return Err("Unrelated payment");
    }
    fulfill(key)?;
    Ok(json!({"ok":true}))
}
fn fulfill(key: &str) -> Res<()> {
    let changed = tx(|t| {
        let mut o = get(O, key, Some(t))?;
        if o["status"] != "pending" && o["status"] != "failed" {
            return Ok(None);
        }
        let mut e = get(E, field(&o, "parent")?, Some(t))?;
        o["status"] = json!("paid");
        o["settled"] = json!(now());
        paid(&mut e, &mut o)?;
        put(E, &e, Some(t))?;
        put(O, &o, Some(t))?;
        Ok(Some((e, o)))
    })?;
    if let Some((e, o)) = changed {
        after(&e, &o)?
    }
    Ok(())
}
fn receipt(v: V) -> Res {
    let key = field(&v, "id")?;
    let mut o = get(O, key, None)?;
    if o["status"] == "pending" || o["status"] == "failed" {
        let s = h::invoice_status(&h::InvoiceStatusRequest {
            payment_hash: field(&o, "hash")?.into(),
            source_id: key.into(),
        });
        if s.paid
            && !s.failed
            && !s.pending
            && i128::from(s.amount_msat) == i128::from(num(&o, "msat"))
        {
            fulfill(key)?;
            o = get(O, key, None)?;
        } else if s.failed && !s.pending && !s.paid && o["status"] == "pending" {
            change(O, key, |row| {
                if row["status"] != "pending" {
                    return Err("Invoice changed");
                }
                row["status"] = json!("failed");
                Ok(())
            })?;
            return Ok(json!({"status":"failed","amount":o["amount"]}));
        }
    }
    if o["tribute"]["status"] == "due" {
        tribute::pay(&o)?;
    }
    let mut out = json!({"status":o["status"],"amount":o["amount"],"title":o["title"],"currency":o["currency"]});
    if o["status"] == "pending" {
        out["pr"] = o["pr"].clone();
    }
    if o["status"] == "paid" {
        deliver(&mut out, &o)?
    }
    Ok(out)
}
#[test]
fn settlement_is_bound_to_the_invoice() {
    let o = json!({"wallet":"w","hash":"h","id":"a","msat":1000});
    let v = json!({"walletId":"w","paymentHash":"h","extension":APP,"status":"success","amount":1000,"pending":false,"extra":{"source_id":"a"}});
    assert!(matches(&o, &v));
    for k in [
        "walletId",
        "paymentHash",
        "extension",
        "status",
        "amount",
        "pending",
        "extra",
    ] {
        let mut bad = v.clone();
        bad[k] = V::Null;
        assert!(!matches(&o, &bad))
    }
}

fn request(url: &str, data: Option<String>) -> Res {
    let r = h::http_request(&h::HttpRequestOptions {
        url: url.into(),
        method: if data.is_some() { "POST" } else { "GET" }.into(),
        headers: vec![(
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        )],
        body: data,
    });
    if !(200..300).contains(&r.status_code) {
        return Err("Provider refused the request");
    }
    serde_json::from_str(&r.body).map_err(|_| "Invalid provider response")
}

fn reserve(_: &V, o: &V) -> Res<()> {
    put(O, o, None)
}
fn paid(e: &mut V, o: &mut V) -> Res<()> {
    o["tribute"] = tribute::due(field(o, "wallet")?, num(o, "amount") / 50);
    update_stats(e, &o["details"], true)
}
fn deliver(_: &mut V, _: &V) -> Res<()> {
    Ok(())
}
