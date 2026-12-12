use super::{
    MAIN, MAX_COUNTER, Stations,
    program::{Deck, Definition},
    stats,
    store::List,
};
use rusqlite::Connection;
use std::time::Duration;

fn database() -> anyhow::Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../schema.sql"))?;
    db.execute_batch(
        "insert into app_metadata values ('track_stats_revision','0'), ('logical_clock_high','100');
         insert into stations(id, kind, track_id, created_at, updated_at, track_changed_at)
           values ('main','shared','a',1,120,1);
         insert into station_definitions(station_id,name,source_type,created_at,updated_at)
           values ('main','Test','filter',1,1);",
    )?;
    Ok(db)
}

#[test]
fn clock_uses_station_and_persisted_highs_across_rollbacks() -> anyhow::Result<()> {
    let db = database()?;
    let stations = Stations::new(&db)?;
    {
        let mut clock = stations.clock.lock();
        let start = clock.sample;
        assert_eq!(clock.observe(90.0, start), 120.0);
        assert_eq!(clock.observe(80.0, start + Duration::from_secs(5)), 125.0);
    }
    stations.persist(&db)?;
    assert_eq!(Stations::new(&db)?.clock.lock().high, 125.0);
    Ok(())
}

#[test]
fn deck_preserves_unplayed_order_across_filter_changes_and_restart() -> anyhow::Result<()> {
    let mut db = database()?;
    let tx = db.transaction()?;
    let def = Definition::read(&tx, MAIN)?;
    let ids = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
    List::Rotation.replace(&tx, MAIN, &ids("d a c b"))?;
    let mut deck = Deck::load(&tx, &def, ids("a b c e"), "a")?;
    assert_eq!(deck.next("a"), "c");
    deck.save(&tx, MAIN)?;
    tx.commit()?;
    assert_eq!(List::Rotation.read(&db, MAIN)?, ids("b"));
    let mut deck = Deck::load(&db, &def, ids("a b c e"), "c")?;
    assert_eq!(deck.next("c"), "b");
    let first = deck.next("b");
    let second = deck.next(&first);
    assert_ne!(first, second);
    assert_ne!(first, "b");
    assert_ne!(second, "b");
    Ok(())
}

#[test]
fn exhausted_stats_revision_rolls_back_early_skip() -> anyhow::Result<()> {
    let mut db = database()?;
    db.execute(
        "update app_metadata set value=? where key='track_stats_revision'",
        [MAX_COUNTER],
    )?;
    {
        let tx = db.transaction()?;
        assert!(stats::record_skip(&tx, "a").is_err());
    }
    assert_eq!(
        db.query_row("select count(*) from skip_counts", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert_eq!(stats::revision(&db)?, MAX_COUNTER);
    Ok(())
}
