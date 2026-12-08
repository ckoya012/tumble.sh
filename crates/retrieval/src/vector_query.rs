//! Shared query geometry and bounds checked before any local or remote search I/O.
use crate::Options;

pub(crate) fn validate_vector_query(
    vector: &[f32],
    dimensions: u32,
    options: Options,
) -> Result<(), String> {
    if vector.len() != dimensions as usize
        || vector.is_empty()
        || vector.iter().any(|n| !n.is_finite())
        || vector.iter().all(|n| *n == 0.0)
        || !(1..=50).contains(&options.limit)
        || options
            .min_score
            .is_some_and(|n| !n.is_finite() || !(-1.0..=1.0).contains(&n))
    {
        return Err("Query vector, dimensions or search bounds invalid".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vectors_and_limits_are_validated_before_database_or_network_access() {
        let options = Options::default();
        assert!(validate_vector_query(&[1.0, 0.5], 2, options).is_ok());
        for vector in [
            vec![1.0],
            vec![0.0, 0.0],
            vec![f32::NAN, 0.5],
            vec![f32::INFINITY, 0.5],
        ] {
            assert!(validate_vector_query(&vector, 2, options).is_err());
        }
        assert!(
            validate_vector_query(
                &[1.0, 0.5],
                2,
                Options {
                    limit: 0,
                    ..options
                }
            )
            .is_err()
        );
        assert!(
            validate_vector_query(
                &[1.0, 0.5],
                2,
                Options {
                    min_score: Some(f64::NAN),
                    ..options
                }
            )
            .is_err()
        );
    }
}
