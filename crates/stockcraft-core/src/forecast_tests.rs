use crate::*;
use chrono::{Duration, NaiveDate};
use rusqlite::params;

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap_or_default()
}

const TODAY: (i32, u32, u32) = (2026, 6, 30);

fn today() -> NaiveDate {
    day(TODAY.0, TODAY.1, TODAY.2)
}

/// A movement on a given day, the way the ledger would hold it.
fn moved(store: &Store, sku: &str, on: NaiveDate, kind: &str, delta: i64) -> Result<i64> {
    store.conn.execute(
        "INSERT INTO movements (created_at, sku, kind, qty_delta, unit_cost_cents, location, reference)
         VALUES (?1, ?2, ?3, ?4, 100, 'A-01', 'test')",
        params![format!("{on}T10:00:00+00:00"), sku, kind, delta],
    )?;
    let id = store.conn.last_insert_rowid();
    store.conn.execute(
        "UPDATE items SET qty_on_hand = qty_on_hand + ?1 WHERE sku = ?2",
        params![delta, sku],
    )?;
    Ok(id)
}

fn item(store: &Store, sku: &str) -> Result<()> {
    store.upsert_item(sku, sku, "", "pcs", "A-01", 5, "1600")?;
    Ok(())
}

/// Sells `per_day` units on each of the last `days` days, after one receipt.
fn steady_seller(store: &Store, sku: &str, received: i64, per_day: i64, days: i64) -> Result<()> {
    item(store, sku)?;
    moved(
        store,
        sku,
        today() - Duration::days(days),
        "GoodsIn",
        received,
    )?;
    for back in 0..days {
        moved(
            store,
            sku,
            today() - Duration::days(back),
            "GoodsOut",
            -per_day,
        )?;
    }
    Ok(())
}

fn line(store: &Store, sku: &str) -> Result<ForecastLine> {
    store
        .forecast(today(), Some(sku))?
        .into_iter()
        .next()
        .ok_or_else(|| StockError::NotFound(sku.into()))
}

#[test]
fn a_steady_seller_gets_the_days_its_stock_lasts() -> Result<()> {
    let store = Store::open_in_memory()?;
    // 200 in, 4 a day for 28 days: 88 left, 22 days of cover.
    steady_seller(&store, "BUNNY", 200, 4, 28)?;
    let l = line(&store, "BUNNY")?;
    assert_eq!(l.daily_rate_milli, 4000);
    assert_eq!(l.days_of_cover, Some(22));
    assert_eq!(l.runs_out_on.as_deref(), Some("2026-07-22"));
    // Lead time 7 and safety 5 by default: order within 10 days.
    assert_eq!(l.order_by.as_deref(), Some("2026-07-10"));
    assert_eq!(l.status, "fine");
    assert_eq!(l.proposed_qty, 0);
    Ok(())
}

#[test]
fn the_proposal_covers_lead_time_and_cover_days_in_whole_packs() -> Result<()> {
    let store = Store::open_in_memory()?;
    // 130 in, 4 a day for 28 days: 18 left, 4 days of cover, so it is late.
    steady_seller(&store, "LATE", 130, 4, 28)?;
    let mut p = store.planning("LATE")?;
    p.pack_size = 24;
    store.set_planning(&p)?;
    let l = line(&store, "LATE")?;
    assert_eq!(l.status, "order_now");
    // 4 a day for 7 + 30 days is 148; 18 are there; 130 more is 6 packs of 24.
    assert_eq!(l.proposed_qty, 144);
    assert_eq!(l.proposed_qty % 24, 0);
    Ok(())
}

#[test]
fn days_without_stock_do_not_lower_the_rate() -> Result<()> {
    let store = Store::open_in_memory()?;
    item(&store, "GAP")?;
    // Sold 5 a day for 10 days, then nothing in stock for 14 days, then
    // restocked 4 days ago and selling 5 a day again.
    moved(&store, "GAP", today() - Duration::days(28), "GoodsIn", 50)?;
    for back in 18..28 {
        moved(
            &store,
            "GAP",
            today() - Duration::days(back),
            "GoodsOut",
            -5,
        )?;
    }
    moved(&store, "GAP", today() - Duration::days(3), "GoodsIn", 100)?;
    for back in 0..4 {
        moved(
            &store,
            "GAP",
            today() - Duration::days(back),
            "GoodsOut",
            -5,
        )?;
    }
    let l = line(&store, "GAP")?;
    assert_eq!(l.sold, 70);
    assert!(l.days_in_stock < 20, "in stock on {} days", l.days_in_stock);
    // Counting the empty days would give 70 / 28 = 2.5 a day.
    assert!(l.daily_rate_milli > 4000, "rate {}", l.daily_rate_milli);
    Ok(())
}

#[test]
fn a_reversed_issue_is_not_a_sale() -> Result<()> {
    let store = Store::open_in_memory()?;
    item(&store, "REV")?;
    store.receive("REV", 100, 100, "PO-1")?;
    let wrong = store.issue("REV", 60, "typed 60 for 6")?;
    store.storno(wrong.id, "typo")?;
    store.issue("REV", 6, "ORD-1")?;
    let now = chrono::Utc::now().date_naive();
    let l = store
        .forecast(now, Some("REV"))?
        .into_iter()
        .next()
        .ok_or_else(|| StockError::NotFound("REV".into()))?;
    assert_eq!(l.sold, 6);
    Ok(())
}

#[test]
fn status_follows_the_stock() -> Result<()> {
    let store = Store::open_in_memory()?;
    steady_seller(&store, "EMPTY", 112, 4, 28)?;
    steady_seller(&store, "SOON", 112 + 60, 4, 28)?;
    item(&store, "SHELF")?;
    moved(&store, "SHELF", today() - Duration::days(80), "GoodsIn", 10)?;
    let all = store.forecast(today(), None)?;
    let status = |sku: &str| {
        all.iter()
            .find(|l| l.sku == sku)
            .map(|l| l.status.clone())
            .unwrap_or_default()
    };
    assert_eq!(status("EMPTY"), "out");
    // 60 left at 4 a day is 15 days; less 12 days of lead and safety: 3 days.
    assert_eq!(status("SOON"), "order_soon");
    assert_eq!(status("SHELF"), "no_sales");
    assert_eq!(all.first().map(|l| l.sku.as_str()), Some("EMPTY"));
    Ok(())
}

#[test]
fn one_busy_first_day_proposes_nothing() -> Result<()> {
    let store = Store::open_in_memory()?;
    item(&store, "NEW")?;
    moved(&store, "NEW", today(), "GoodsIn", 20)?;
    moved(&store, "NEW", today(), "GoodsOut", -7)?;
    let l = line(&store, "NEW")?;
    assert_eq!(l.status, "too_new");
    assert_eq!(l.proposed_qty, 0);
    assert_eq!(l.order_by, None);
    Ok(())
}

#[test]
fn planning_is_validated_and_kept() -> Result<()> {
    let store = Store::open_in_memory()?;
    item(&store, "P")?;
    let mut p = store.planning("P")?;
    assert_eq!(
        (p.lead_time_days, p.pack_size, p.purpose.as_str()),
        (7, 1, "sale")
    );
    p.lead_time_days = 21;
    p.purpose = "part".into();
    p.group = "fasteners".into();
    assert_eq!(store.set_planning(&p)?, p);
    assert_eq!(store.planning("P")?, p);
    p.pack_size = 0;
    assert!(store.set_planning(&p).is_err());
    p.pack_size = 1;
    p.purpose = "gift".into();
    assert!(store.set_planning(&p).is_err());
    assert!(store.planning("NOPE").is_err());
    Ok(())
}

#[test]
fn easter_matches_known_years() {
    for (year, month, d) in [
        (2008, 3, 23),
        (2019, 4, 21),
        (2024, 3, 31),
        (2025, 4, 20),
        (2026, 4, 5),
        (2027, 3, 28),
        (2038, 4, 25),
    ] {
        assert_eq!(easter_sunday(year), Some(day(year, month, d)), "{year}");
    }
}

#[test]
fn calendars_differ_by_country_and_follow_easter() -> Result<()> {
    let at = calendar("at", 2026)?;
    let de = calendar("DE", 2026)?;
    let has = |cal: &[CalendarDay], date: &str, kind: &str| {
        cal.iter().any(|d| d.date == date && d.kind == kind)
    };
    // Easter Monday and Whit Monday in both; Good Friday only in Germany,
    // 26 October only in Austria.
    assert!(has(&at, "2026-04-06", "public_holiday") && has(&de, "2026-04-06", "public_holiday"));
    assert!(has(&at, "2026-05-25", "public_holiday"));
    assert!(has(&de, "2026-04-03", "public_holiday") && !has(&at, "2026-04-03", "public_holiday"));
    assert!(has(&at, "2026-10-26", "public_holiday") && !has(&de, "2026-10-26", "public_holiday"));
    // Mother's Day and the first Sunday of Advent of 2026.
    assert!(has(&at, "2026-05-10", "season"));
    assert!(has(&at, "2026-11-29", "season"));
    assert!(at.windows(2).all(|w| w[0].date <= w[1].date));
    assert!(calendar("FR", 2026).is_err());
    Ok(())
}
