//! Judges whether a docblock variable is a near-match typo of a declared
//! parameter name - a difference of case, a trailing comma, a plural, a
//! snake/camel spelling, or a one- or two-character slip.

/// The largest edit distance still read as a typo of the same name.
const MAX_DISTANCE: usize = 2;

/// Whether two variable names, each with or without its leading `$`, differ by
/// at most a couple of edits once normalized. An exact match counts too.
pub fn is_near_match(first: &str, second: &str) -> bool {
    let normalized_first = normalize(first);
    if normalized_first.is_empty() {
        return false;
    }
    levenshtein_within(&normalized_first, &normalize(second), MAX_DISTANCE)
}

/// The variable without its leading `$` and trailing non-identifier
/// characters, lowercased.
fn normalize(name: &str) -> String {
    let trimmed = name.strip_prefix('$').unwrap_or(name);
    trimmed
        .trim_end_matches(|char: char| char != '_' && !char.is_ascii_alphanumeric())
        .to_lowercase()
}

/// Whether the byte edit distance between two strings is at most limit.
fn levenshtein_within(first: &str, second: &str, limit: usize) -> bool {
    if first == second {
        return true;
    }
    if first.len().abs_diff(second.len()) > limit {
        return false;
    }
    let (first, second) = (first.as_bytes(), second.as_bytes());

    let mut previous: Vec<usize> = (0..=second.len()).collect();
    let mut current = vec![0; second.len() + 1];
    for row in 1..=first.len() {
        current[0] = row;
        for column in 1..=second.len() {
            let cost = usize::from(first[row - 1] != second[column - 1]);
            current[column] = (previous[column] + 1)
                .min(current[column - 1] + 1)
                .min(previous[column - 1] + cost);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[second.len()] <= limit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn judges_near_matches() {
        let cases = [
            ("$scopingservice", "$scopingService", true),
            ("$guests", "$guest", true),
            ("$optional_parameter", "$optional_parameters", true),
            ("$intrface_name", "$interface_name", true),
            ("$ccopingService", "$scopingService", true),
            ("$startdate", "$start_date", true),
            ("$paymentcontract_uuid", "$payment_contract_uuid", true),
            ("$item,", "$item", true),
            ("$roomres_id", "$room_reservation", false),
            ("$", "$a", false),
        ];
        for (first, second, expected) in cases {
            assert_eq!(is_near_match(first, second), expected, "{first} vs {second}");
        }
    }
}
