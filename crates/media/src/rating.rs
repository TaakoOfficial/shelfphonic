//! The youngest age a book suits, from the few places a file really says so. Nothing is
//! guessed from genres or descriptions: a book that says nothing is unrated.

/// What a `ComicInfo.xml` file calls a rating. "Unknown" and "Rating Pending" rate nothing.
pub fn from_comic(rating: &str) -> Option<u8> {
    Some(match rating.trim().to_ascii_lowercase().as_str() {
        "early childhood" | "everyone" | "g" => 0,
        "kids to adults" => 6,
        "everyone 10+" | "pg" => 10,
        "teen" => 13,
        "ma15+" => 15,
        "m" | "mature 17+" => 17,
        "r18+" | "adults only 18+" | "x18+" => 18,
        _ => return None,
    })
}

/// An age or a range of ages as schema.org writes `typicalAgeRange`: "13", "13+" or
/// "13-17". The youngest is what counts; ages past adulthood count as 18.
pub fn from_age_range(range: &str) -> Option<u8> {
    let range = range.trim();
    let youngest: String = range.chars().take_while(char::is_ascii_digit).collect();
    let rest = &range[youngest.len()..];
    if !(rest.is_empty() || rest.starts_with(['+', '-'])) {
        return None;
    }
    youngest.parse::<u32>().ok().map(|age| age.min(18) as u8)
}

/// The "explicit" mark iTunes and podcast tools put on audio: 1, or 4 as older files have
/// it. It names no age, so it counts as adults only. "Clean" (2) rates nothing.
pub fn from_advisory(advisory: &str) -> Option<u8> {
    matches!(advisory.trim(), "1" | "4").then_some(18)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_really_said() {
        assert_eq!(from_comic("Everyone"), Some(0));
        assert_eq!(from_comic(" mature 17+ "), Some(17));
        assert_eq!(from_comic("Rating Pending"), None);
        assert_eq!(from_comic("nonsense"), None);
        assert_eq!(from_age_range("13"), Some(13));
        assert_eq!(from_age_range("9-12"), Some(9));
        assert_eq!(from_age_range("16+"), Some(16));
        assert_eq!(from_age_range("21"), Some(18));
        for odd in ["", "teens", "13 and up", "-5", "99999999999"] {
            assert_eq!(from_age_range(odd), None, "{odd}");
        }
        assert_eq!(from_advisory("1"), Some(18));
        assert_eq!(from_advisory("2"), None);
        assert_eq!(from_advisory("0"), None);
    }
}
