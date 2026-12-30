use super::{CaRestore, KNOWN_MAX, ParseError, parse, render};
use pods_proto::addr::BdAddr;

fn device(last: u8) -> BdAddr {
    BdAddr::from([0x0a, 0x1b, 0x2c, 0x3d, 0x4e, last])
}

#[test]
fn an_owner_record_has_one_json_line_with_lowercase_addresses() {
    let mut owed = CaRestore::default();
    owed.insert(device(0x5f));
    assert_eq!(
        render(&owed),
        "{\"version\":1,\"devices\":[\"0a1b2c3d4e5f\"]}\n"
    );
    assert_eq!(parse(&render(&owed)), Ok(owed));
}

#[test]
fn only_distinct_devices_count_and_the_oldest_is_evicted() {
    let mut owed = CaRestore::default();
    let limit = u8::try_from(KNOWN_MAX).unwrap();
    for last in 0..limit {
        owed.insert(device(last));
    }
    assert_eq!(parse(&render(&owed)), Ok(owed.clone()));
    owed.insert(device(0));
    owed.insert(device(limit));
    assert!(!owed.contains(device(0)));
    for last in 1..=limit {
        assert!(owed.contains(device(last)));
        owed.remove(device(last));
        assert!(!owed.contains(device(last)));
    }
    assert!(owed.is_empty());
}

#[test]
fn only_valid_bounded_records_are_loaded() {
    for (document, error) in [
        ("[]", ParseError::Object),
        ("{", ParseError::Object),
        (r#"{"version":2,"devices":[]}"#, ParseError::Version),
        (r#"{"version":1}"#, ParseError::Devices),
        (r#"{"version":1,"devices":null}"#, ParseError::Devices),
        (r#"{"version":1,"devices":[7]}"#, ParseError::Address),
        (
            r#"{"version":1,"devices":["0011223344a"]}"#,
            ParseError::Address,
        ),
        (
            r#"{"version":1,"devices":["0011223344gg"]}"#,
            ParseError::Address,
        ),
    ] {
        assert_eq!(parse(document), Err(error));
    }

    let devices = vec!["0011223344aa"; KNOWN_MAX + 1];
    let document = serde_json::json!({"version": 1, "devices": devices});
    assert_eq!(parse(&document.to_string()), Err(ParseError::Devices));
    let duplicate = r#"{"version":1,"devices":["0a1b2c3d4e5f","0a1b2c3d4e5f"]}"#;
    assert_eq!(parse(duplicate).unwrap().devices, [device(0x5f)]);
    assert!(parse(r#"{"version":1,"devices":[]}"#).unwrap().is_empty());
}
