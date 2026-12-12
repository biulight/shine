use super::*;

#[test]
fn managed_json_preserves_exact_numbers_through_edits_and_recovery() {
    let keys = vec!["owned".into()];
    let original = br#"{"owned":18446744073709551617,"personal":[121.55634378118731,{"id":18446744073709551619}],"nested":{"$serde_json::private::Number":"123"}}"#;
    let desired = br#"{"owned":18446744073709551618}"#;
    let merged = merge_managed_json_bytes(Some(original), desired, &keys).unwrap();
    let removed = remove_managed_json_bytes(&merged, &keys).unwrap();
    let restored = restore_managed_json_bytes(&removed, original, &keys).unwrap();
    for bytes in [&merged, &removed, &restored] {
        // A second lossy parse would mask the same rounding error.
        let text = std::str::from_utf8(bytes).unwrap();
        assert!(text.contains("121.55634378118731"), "{text}");
        assert!(text.contains("18446744073709551619"), "{text}");
        assert!(text.contains(r#""$serde_json::private::Number": "123""#));
    }
    assert!(
        std::str::from_utf8(&restored)
            .unwrap()
            .contains("18446744073709551617")
    );
    assert!(!managed_json_keys_match(&merged, original, &keys).unwrap());
    assert_eq!(
        installed_json_hash(&merged, &keys).unwrap(),
        Some(managed_json_hash(desired, &keys).unwrap())
    );
    assert_ne!(
        installed_json_hash(&merged, &keys).unwrap(),
        installed_json_hash(original, &keys).unwrap()
    );
}

#[test]
fn compatible_decimal_spellings_keep_receipt_identity_without_rounding() {
    let keys = vec!["a".into()];
    assert_eq!(
        managed_json_hash(br#"{"a":-0}"#, &keys).unwrap(),
        hash_content(b"{\n  \"a\": -0.0\n}\n")
    );
    let old = b"{\n  \"a\": [\n    1.0,\n    0.00001,\n    5000.0\n  ]\n}\n";
    let equivalent = br#"{"a":[1.00,1e-5,5e3]}"#;
    assert_eq!(
        managed_json_hash(equivalent, &keys).unwrap(),
        hash_content(old)
    );
    assert!(managed_json_keys_match(old, equivalent, &keys).unwrap());
    for changed in [
        br#"{"a":[1.00000000000000001,1e-5,5e3]}"#.as_slice(),
        br#"{"a":[1.0,1e-5,5000.00000000000001]}"#,
    ] {
        assert_ne!(
            managed_json_hash(changed, &keys).unwrap(),
            hash_content(old)
        );
        assert!(!managed_json_keys_match(old, changed, &keys).unwrap());
    }
}

#[test]
fn legacy_rounded_receipt_does_not_authorize_a_different_integer() {
    let keys = vec!["a".into()];
    let legacy = b"{\n  \"a\": 1.8446744073709552e+19\n}\n";
    let hash = Some(hash_content(legacy));
    assert_eq!(installed_json_hash(legacy, &keys).unwrap(), hash);
    assert_ne!(
        installed_json_hash(br#"{"a":18446744073709551618}"#, &keys).unwrap(),
        hash
    );
    for invalid in [
        r#"{"a":1,}"#,
        "{a:1}",
        r#"{"a":1e999}"#,
        "{\"a\":\"raw\nnewline\"}",
    ] {
        assert!(
            managed_json_hash(invalid.as_bytes(), &keys).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn managed_json_subset_bytes_and_receipt_hash_stay_stable() {
    let keys = vec!["zeta".into(), "alpha".into()];
    let source = br#"{"zeta":null,"ignored":"secret","alpha":1}"#;
    let golden = b"{\n  \"alpha\": 1,\n  \"zeta\": null\n}\n";
    assert_eq!(
        merge_managed_json_bytes(None, source, &keys).unwrap(),
        golden
    );
    assert_eq!(
        managed_json_hash(source, &keys).unwrap(),
        5755204479466105163
    );
    assert_eq!(
        installed_json_hash(br#"{"other":true,"alpha":1,"zeta":null}"#, &keys).unwrap(),
        Some(5755204479466105163)
    );
}

#[test]
fn managed_json_keeps_absent_partial_and_null_states_distinct() {
    let keys = vec!["alpha".into(), "zeta".into()];
    assert_eq!(installed_json_hash(br#"{"other":1}"#, &keys).unwrap(), None);
    assert!(managed_json_keys_absent(br#"{"other":1}"#, &keys).unwrap());
    assert!(!managed_json_keys_absent(br#"{"zeta":null}"#, &keys).unwrap());
    assert_eq!(
        installed_json_hash(br#"{"alpha":1}"#, &keys).unwrap(),
        Some(managed_json_hash(br#"{"alpha":1}"#, &["alpha".into()]).unwrap())
    );
    assert!(!managed_json_keys_match(br#"{}"#, br#"{"zeta":null}"#, &keys).unwrap());
    assert_eq!(
        managed_json_payload(br#"{"alpha":1}"#, &keys)
            .unwrap_err()
            .to_string(),
        "json-merge: source missing managed key `zeta`"
    );
}

#[test]
fn managed_json_merge_remove_and_restore_preserve_current_unrelated_values() {
    let keys = vec!["owned".into(), "removed".into()];
    let current = br#"{"owned":{"old":1},"removed":2,"user":{"live":true}}"#;
    let merged = merge_managed_json_bytes(
        Some(current),
        br#"{"owned":{"next":3},"removed":null,"ignored":false}"#,
        &keys,
    )
    .unwrap();
    assert_eq!(
        serde_json::from_slice::<JsonValue>(&merged).unwrap(),
        serde_json::json!({"owned":{"next":3},"removed":null,"user":{"live":true}})
    );
    let restored =
        restore_managed_json_bytes(&merged, br#"{"owned":null,"user":"old"}"#, &keys).unwrap();
    assert_eq!(
        serde_json::from_slice::<JsonValue>(&restored).unwrap(),
        serde_json::json!({"owned":null,"user":{"live":true}})
    );
    let removed = remove_managed_json_bytes(&restored, &keys).unwrap();
    assert_eq!(
        serde_json::from_slice::<JsonValue>(&removed).unwrap(),
        serde_json::json!({"user":{"live":true}})
    );
}

#[test]
fn managed_json_errors_retain_context_and_validation_order() {
    #[track_caller]
    fn assert_object_error<T: std::fmt::Debug>(result: Result<T>, context: &str) {
        assert_eq!(
            result.unwrap_err().to_string(),
            format!("json-merge: {context} must be a JSON object")
        );
    }

    let keys = vec!["owned".into()];
    assert_object_error(
        merge_managed_json_bytes(Some(b"[]"), b"null", &keys),
        "source",
    );
    assert_object_error(
        merge_managed_json_bytes(Some(b"[]"), br#"{"owned":1}"#, &keys),
        "destination",
    );
    assert_object_error(
        restore_managed_json_bytes(b"[]", b"null", &keys),
        "destination",
    );
    assert_object_error(
        restore_managed_json_bytes(b"{}", b"null", &keys),
        "rollback",
    );
    assert_object_error(managed_json_keys_match(b"{}", b"[]", &keys), "comparison");
    assert_object_error(installed_json_hash(b"{", &keys), "destination");
}
