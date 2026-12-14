//! Reads a fixture written by the official bbolt library (`scripts/fixtures/gen-bolt`)
//! and compares every bucket with the expectation the generator wrote.

use std::collections::BTreeMap;

use crane_migrate::bolt::{Bolt, BoltError, Entry};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn reads_every_bucket_of_the_fixture() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let db = Bolt::open(std::fs::read(dir.join("sample.db")).unwrap()).unwrap();
    let expected: BTreeMap<String, BTreeMap<String, String>> =
        serde_json::from_slice(&std::fs::read(dir.join("sample.json")).unwrap()).unwrap();

    let mut top = db.buckets(&[]).unwrap();
    top.sort();
    assert_eq!(top, ["outer", "stacks", "users", "version"]);
    assert_eq!(db.buckets(&["outer"]).unwrap(), ["inner"]);

    for (path, want) in &expected {
        let parts: Vec<&str> = path.split('/').collect();
        let got: BTreeMap<String, String> = db
            .entries(&parts)
            .unwrap()
            .into_iter()
            .filter_map(|(k, v)| match v {
                Entry::Value(v) => Some((hex(&k), String::from_utf8(v).unwrap())),
                Entry::Bucket => None,
            })
            .collect();
        assert_eq!(&got, want, "bucket {path}");
    }
    // Latest transaction is visible (written after the first one).
    assert_eq!(db.get(&["version"], b"INSTANCE_ID").unwrap().as_deref(), Some(&b"\"fixture\""[..]));
    assert_eq!(db.get(&["users"], &600u64.to_be_bytes()).unwrap().map(|v| v.len() > 10), Some(true));
    assert_eq!(db.entries(&["nope"]).unwrap_err(), BoltError::NoBucket("nope".into()));
}
