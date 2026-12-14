use agent_vault_starter::logic::*;

const CUSTOMER: &[u8] = include_bytes!("../examples/customer.json");
const RULES: &[u8] = include_bytes!("../examples/rules.json");
const USER: &[u8] = &[0x11; 20];

/// Midnight UTC on a civil date, as cluster seconds.
fn at(y: i64, m: u32, d: u32) -> u64 {
    let mut days = 0i64;
    while civil_from_days(days) < (y, m, d) {
        days += 1;
    }
    (days * 86_400) as u64
}

fn customer() -> CustomerRecord {
    parse_record(CUSTOMER).expect("example record is valid")
}

fn ask(rules: &str) -> Rules {
    parse_rules(format!(r#"{{"rules":{rules}}}"#).as_bytes()).expect("valid rules")
}

#[test]
fn example_rules_all_pass_for_example_customer() {
    let answers = evaluate(&customer(), &parse_rules(RULES).unwrap(), at(2026, 11, 17)).unwrap();
    assert_eq!(answers.len(), 6);
    assert!(answers.values().all(|ok| *ok), "{answers:?}");
}

#[test]
fn answers_never_contain_a_value() {
    let answers = evaluate(&customer(), &parse_rules(RULES).unwrap(), at(2026, 11, 17)).unwrap();
    let out = serde_json::to_string(&answers).unwrap();
    for value in ["Alex", "1990", "GB82", "452300", "385000", "95000", "London", "alex@example.com", "Example Ltd"] {
        assert!(!out.contains(value), "{value} leaked into {out}");
    }
}

#[test]
fn age_turns_on_the_birthday() {
    let rules = ask(r#"{"min_age":36}"#);
    assert!(!evaluate(&customer(), &rules, at(2026, 4, 11)).unwrap()["min_age"]);
    assert!(evaluate(&customer(), &rules, at(2026, 4, 12)).unwrap()["min_age"]);
}

#[test]
fn expired_id_fails() {
    let rules = ask(r#"{"id_not_expired":true}"#);
    assert!(evaluate(&customer(), &rules, at(2031, 4, 11)).unwrap()["id_not_expired"]);
    assert!(!evaluate(&customer(), &rules, at(2031, 4, 12)).unwrap()["id_not_expired"]);
}

#[test]
fn income_below_threshold_fails() {
    let answers = evaluate(&customer(), &ask(r#"{"min_monthly_income_cents":400000}"#), at(2026, 11, 17)).unwrap();
    assert!(!answers["min_monthly_income_cents"]);
}

#[test]
fn account_tenure_counts_whole_months() {
    let rules = ask(r#"{"account_open_min_months":12}"#);
    assert!(!evaluate(&customer(), &rules, at(2020, 6, 2)).unwrap()["account_open_min_months"]);
    assert!(evaluate(&customer(), &rules, at(2020, 6, 3)).unwrap()["account_open_min_months"]);
}

#[test]
fn residency_and_kyc() {
    let mut record = customer();
    record.kyc.status = KycStatus::Pending;
    let answers = evaluate(&record, &ask(r#"{"residency_in":["FR"],"kyc_verified":true}"#), at(2026, 11, 17)).unwrap();
    assert!(!answers["residency_in"]);
    assert!(!answers["kyc_verified"]);
}

#[test]
fn agent_cannot_store_or_forget() {
    assert_eq!(self_only_key(Some(USER), true), Err(VaultError::DelegatedCallerNotAllowed));
    assert_eq!(self_only_key(None, false), Err(VaultError::NoCallingUser));
    assert_eq!(self_only_key(Some(USER), false), Ok(record_key(USER)));
}

#[test]
fn check_reads_only_the_calling_customer() {
    assert_eq!(subject_key(Some(USER)), Ok(b"1111111111111111111111111111111111111111".to_vec()));
    assert_eq!(subject_key(None), Err(VaultError::NoCallingUser));
}

#[test]
fn record_validation() {
    let mut v: serde_json::Value = serde_json::from_slice(CUSTOMER).unwrap();
    v["date_of_birth"] = "12/04/1990".into();
    let err = parse_record(&serde_json::to_vec(&v).unwrap()).unwrap_err();
    assert!(err.to_string().contains("date_of_birth"), "{err}");
    assert!(!err.to_string().contains("12/04/1990"), "error must not echo the value");

    let mut v: serde_json::Value = serde_json::from_slice(CUSTOMER).unwrap();
    v["ssn"] = "123".into();
    assert!(parse_record(&serde_json::to_vec(&v).unwrap()).is_err(), "unknown fields are rejected");
}

#[test]
fn rules_validation() {
    assert!(parse_rules(br#"{"rules":{}}"#).is_err());
    assert!(parse_rules(br#"{"rules":{"kyc_verified":false}}"#).is_err());
    assert!(parse_rules(br#"{"rules":{"residency_in":[]}}"#).is_err());
    assert!(parse_rules(br#"{"rules":{"credit_score":700}}"#).is_err());
}

#[test]
fn record_without_liabilities_still_parses() {
    // Records stored before `liabilities` existed must keep working.
    let mut v: serde_json::Value = serde_json::from_slice(CUSTOMER).unwrap();
    v.as_object_mut().unwrap().remove("liabilities");
    let record = parse_record(&serde_json::to_vec(&v).unwrap()).expect("old record shape is valid");
    assert_eq!(record.liabilities, None);
    let answers = evaluate(&record, &ask(r#"{"max_debt_to_income_pct":0}"#), at(2026, 11, 17)).unwrap();
    assert!(answers["max_debt_to_income_pct"], "no liabilities means no debt");
}

#[test]
fn tax_residency() {
    let answers = evaluate(&customer(), &ask(r#"{"tax_residency_in":["GB"]}"#), at(2026, 11, 17)).unwrap();
    assert!(answers["tax_residency_in"]);
    let answers = evaluate(&customer(), &ask(r#"{"tax_residency_in":["US","DE"]}"#), at(2026, 11, 17)).unwrap();
    assert!(!answers["tax_residency_in"]);
}

#[test]
fn id_valid_for_whole_months() {
    // ID expires 2031-04-11.
    let rules = ask(r#"{"id_valid_for_months":6}"#);
    assert!(evaluate(&customer(), &rules, at(2030, 10, 11)).unwrap()["id_valid_for_months"]);
    assert!(!evaluate(&customer(), &rules, at(2030, 10, 12)).unwrap()["id_valid_for_months"]);
    // Already expired never passes, even for zero months.
    assert!(!evaluate(&customer(), &ask(r#"{"id_valid_for_months":0}"#), at(2031, 4, 12)).unwrap()["id_valid_for_months"]);
}

#[test]
fn kyc_freshness() {
    // KYC verified 2025-01-20.
    let rules = ask(r#"{"kyc_verified_within_months":12}"#);
    assert!(evaluate(&customer(), &rules, at(2026, 1, 19)).unwrap()["kyc_verified_within_months"]);
    assert!(!evaluate(&customer(), &rules, at(2026, 1, 20)).unwrap()["kyc_verified_within_months"]);
    let mut record = customer();
    record.kyc.status = KycStatus::Pending;
    assert!(!evaluate(&record, &rules, at(2025, 2, 1)).unwrap()["kyc_verified_within_months"]);
}

#[test]
fn debt_to_income() {
    // 95,000 debt on 385,000 income is about 24.7%.
    let at_ = at(2026, 11, 17);
    assert!(evaluate(&customer(), &ask(r#"{"max_debt_to_income_pct":25}"#), at_).unwrap()["max_debt_to_income_pct"]);
    assert!(!evaluate(&customer(), &ask(r#"{"max_debt_to_income_pct":24}"#), at_).unwrap()["max_debt_to_income_pct"]);
    let mut record = customer();
    record.employment.monthly_net_income_cents = 0;
    assert!(!evaluate(&record, &ask(r#"{"max_debt_to_income_pct":100}"#), at_).unwrap()["max_debt_to_income_pct"]);
}

#[test]
fn new_rules_validation() {
    assert!(parse_rules(br#"{"rules":{"tax_residency_in":["gb"]}}"#).is_err());
    assert!(parse_rules(br#"{"rules":{"kyc_verified_within_months":0}}"#).is_err());
    assert!(parse_rules(br#"{"rules":{"max_debt_to_income_pct":101}}"#).is_err());
    assert!(parse_rules(br#"{"rules":{"max_debt_to_income_pct":100}}"#).is_ok());
}

#[test]
fn stats_is_tenant_only() {
    let tenant = [7u8; 20];
    assert!(tenant_only(Some(&tenant), false, &tenant).is_ok());
    assert_eq!(tenant_only(Some(&[8u8; 20]), false, &tenant), Err(VaultError::NotTenant));
    assert_eq!(tenant_only(Some(&tenant), true, &tenant), Err(VaultError::NotTenant));
    assert_eq!(tenant_only(None, false, &tenant), Err(VaultError::NoCallingUser));
}

#[test]
fn record_key_range_covers_every_record() {
    for did in [[0u8; 20], [0xffu8; 20], [0x5au8; 20]] {
        let key = record_key(&did);
        assert!(key.as_slice() >= RECORD_KEYS_START && key.as_slice() < RECORD_KEYS_END);
        assert!(key_after(&key).as_slice() > key.as_slice());
    }
}
