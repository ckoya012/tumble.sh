use super::*;
use serde_json::json;
#[test]
fn missing_is_not_zero_and_subsets_are_not_added_twice() {
    assert_eq!(Observation::parse(&Value::Null), Observation::Missing);
    assert_eq!(
        Observation::parse(&json!({"prompt_tokens":0,"completion_tokens":0,"total_tokens":0})),
        Observation::Reported(Tokens {
            input: 0,
            output: 0,
            cached: None,
            reasoning: None
        })
    );
    assert_eq!(
        Observation::parse(
            &json!({"input_tokens":100,"output_tokens":20,"input_tokens_details":{"cached_tokens":40},"output_tokens_details":{"reasoning_tokens":5}})
        ),
        Observation::Reported(Tokens {
            input: 100,
            output: 20,
            cached: Some(40),
            reasoning: Some(5)
        })
    );
}
#[test]
fn malformed_negative_fractional_overflow_and_inconsistent_usage_are_unknown() {
    for value in [
        json!({}),
        json!({"prompt_tokens":-1,"completion_tokens":1}),
        json!({"prompt_tokens":1.5,"completion_tokens":1}),
        json!({"prompt_tokens":i64::MAX,"completion_tokens":1}),
        json!({"prompt_tokens":"1","completion_tokens":1}),
        json!({"prompt_tokens":1,"completion_tokens":1,"total_tokens":3}),
        json!({"prompt_tokens":1,"completion_tokens":1,"prompt_tokens_details":{"cached_tokens":2}}),
        json!({"prompt_tokens":1,"completion_tokens":1,"completion_tokens_details":{"reasoning_tokens":-1}}),
    ] {
        assert_eq!(Observation::parse(&value), Observation::Invalid);
    }
}
#[test]
fn prices_are_explicit_exact_and_integer_rounded_without_subset_double_counting() {
    let pricing=Pricing::parse(r#"[{"provider":"https://example.org","model":"test","input_microusd_per_million":1000000,"output_microusd_per_million":2000000,"cached_input_microusd_per_million":500000}]"#).unwrap();
    assert!(
        pricing
            .price("https://other.example", "test", None)
            .is_none()
    );
    assert!(
        pricing
            .price("https://example.org", "test", Some("other-model"))
            .is_none()
    );
    let price = pricing.price("https://example.org", "test", None).unwrap();
    let t = Tokens {
        input: 100,
        output: 20,
        cached: Some(40),
        reasoning: Some(5),
    };
    assert_eq!(cost(&t, &price), Some(120));
    let tiny = Price {
        input_microusd_per_million: 1,
        output_microusd_per_million: 0,
        ..price
    };
    assert_eq!(
        cost(
            &Tokens {
                input: 1,
                output: 0,
                cached: None,
                reasoning: None
            },
            &tiny
        ),
        Some(1)
    );
    assert!(Pricing::parse(r#"[{"provider":"https://user:secret@example.org","model":"test","input_microusd_per_million":0,"output_microusd_per_million":0}]"#).is_err());
    assert!(Pricing::parse(r#"[{"provider":"https://example.org","model":"test","input_microusd_per_million":-1,"output_microusd_per_million":0}]"#).is_err());
    assert!(Pricing::parse("not-json").is_err());
    assert!(
        Pricing::default()
            .price("https://example.org", "model:free", None)
            .is_none()
    );
}
