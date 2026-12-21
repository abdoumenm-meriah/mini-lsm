use mini_lsm::Db;
use std::collections::BTreeMap;
use std::io::Write;
use tempfile::tempdir;
#[test]
fn generations_and_tombstones() {
    let dir = tempdir().unwrap();
    let mut model = BTreeMap::new();
    for round in 0..5 {
        let mut db = Db::open(dir.path(), 41).unwrap();
        assert!(Db::open(dir.path(), 41).is_err());
        for i in 0..180 {
            let k = format!("{:03}", (i * 13 + round) % 101);
            let v = if (round + i) % 7 == 0 {
                None
            } else {
                Some(format!("{round}/{i}"))
            };
            match &v {
                None => {
                    model.remove(&k);
                }
                Some(x) => {
                    model.insert(k.clone(), x.clone());
                }
            }
            db.write(k, v).unwrap();
        }
        for i in 0..110 {
            let k = format!("{i:03}");
            assert_eq!(db.get(&k).unwrap(), model.get(&k).cloned());
        }
        let expected: Vec<_> = model
            .range("020".to_string().."084".to_string())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        assert_eq!(db.scan("020", "084").unwrap(), expected);
    }
}
#[test]
fn replay_discards_only_short_tail() {
    let d = tempdir().unwrap();
    let mut db = Db::open(d.path(), 8).unwrap();
    db.write("a".into(), Some("x".into())).unwrap();
    drop(db);
    let path = d.path().join("wal");
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&[1, 2])
        .unwrap();
    let mut db = Db::open(d.path(), 8).unwrap();
    assert_eq!(db.get("a").unwrap().as_deref(), Some("x"));
    db.flush().unwrap();
    assert_eq!(db.get("a").unwrap(), db.get("a").unwrap());
    assert!(db.stats.cache_hits > 0);
    db.write("b".into(), None).unwrap();
    drop(db);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[8] ^= 1;
    std::fs::write(path, bytes).unwrap();
    assert!(Db::open(d.path(), 8).is_err());
}
