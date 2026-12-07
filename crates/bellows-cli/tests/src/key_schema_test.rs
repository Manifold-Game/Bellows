use super::*;

#[test]
fn key_schema_flag_prints_the_number_and_the_digest() {
    let output = key_schema_output();
    let fields: Vec<&str> = output.split(' ').collect();
    assert_eq!(fields.len(), 2, "{output:?}");
    assert_eq!(fields[0], KEY_SCHEMA.to_string());
    assert_eq!(fields[1].len(), 64, "{output:?}");
    assert!(
        fields[1].bytes().all(|b| b.is_ascii_hexdigit()),
        "{output:?}"
    );
    assert_eq!(fields[1], key_schema_fingerprint());
    let cli = Cli::try_parse_from(["bellows", "--key-schema"]).unwrap();
    assert!(cli.key_schema);
    assert!(cli.command.is_none());
    // It stands alone, and an ordinary command leaves it off.
    assert!(Cli::try_parse_from(["bellows", "--key-schema", "doctor"]).is_err());
    let cli = Cli::try_parse_from(["bellows", "doctor"]).unwrap();
    assert!(!cli.key_schema);
}
