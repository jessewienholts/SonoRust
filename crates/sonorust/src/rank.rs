//! Bepaalt hoe goed een zoekresultaat bij de zoekterm past, zodat het beste bovenaan komt.

/// Hoe goed een resultaat past. Lager is beter; bij gelijke stand blijft de volgorde van de bron staan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Match {
    /// De naam is precies de zoekterm, of de zoekterm is titel en artiest samen.
    Exact,
    /// De naam begint met de zoekterm.
    Start,
    /// De zoekterm staat als geheel in de naam.
    Whole,
    /// Alle woorden staan in de naam.
    Words,
    /// Alle woorden staan in de naam en de artiest samen.
    WithArtist,
    Other,
}

/// Sorteert `found` op hoe goed het bij `query` past. `about` geeft de titel, de artiest en of het een podcast is.
/// Podcasts komen na al het andere dat even goed past.
pub fn sort<T>(found: &mut [T], query: &str, about: impl Fn(&T) -> (&str, &str, bool)) {
    let query = plain(query);
    found.sort_by_cached_key(|thing| {
        let (title, artist, podcast) = about(thing);
        (compare(&query, &plain(title), &plain(artist)), podcast)
    });
}

/// Alle drie de teksten zijn al vereenvoudigd met `plain`.
fn compare(query: &str, title: &str, artist: &str) -> Match {
    if query.is_empty() {
        return Match::Other;
    }
    let has_all = |text: &str| query.split(' ').all(|word| text.split(' ').any(|w| w == word));
    // Met spaties eromheen past "radio 2" niet op "radio 24".
    let (inside, whole) = (format!(" {title} "), format!(" {query} "));
    let joined = |text: &str| text.replace(' ', "");
    if joined(title) == joined(query)
        || !artist.is_empty() && (format!("{title} {artist}") == query || format!("{artist} {title}") == query)
    {
        Match::Exact
    } else if inside.starts_with(&whole) {
        Match::Start
    } else if inside.contains(&whole) {
        Match::Whole
    } else if has_all(title) {
        Match::Words
    } else if has_all(&format!("{title} {artist}")) {
        Match::WithArtist
    } else {
        Match::Other
    }
}

/// Kleine letters zonder accenten, en alleen spaties tussen de woorden.
fn plain(text: &str) -> String {
    let mut simple = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        match c {
            'à'..='å' => simple.push('a'),
            'ç' => simple.push('c'),
            'è'..='ë' => simple.push('e'),
            'ì'..='ï' => simple.push('i'),
            'ñ' => simple.push('n'),
            'ò'..='ö' | 'ø' => simple.push('o'),
            'ù'..='ü' => simple.push('u'),
            'ý' | 'ÿ' => simple.push('y'),
            // Een apostrof hoort bij het woord, en losse accenten bij de letter ervoor.
            '\'' | '’' | '‘' | '\u{300}'..='\u{36f}' => {}
            c if c.is_alphanumeric() => simple.push(c),
            _ => simple.push(' '),
        }
    }
    simple.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order<'a>(query: &str, mut found: Vec<(&'a str, &'a str, bool)>) -> Vec<&'a str> {
        sort(&mut found, query, |&(title, artist, podcast)| (title, artist, podcast));
        found.into_iter().map(|(title, ..)| title).collect()
    }

    #[test]
    fn the_best_match_comes_first() {
        let found = vec![
            ("Iets anders", "", false),
            ("Radio 2 van de NPO", "", false),
            ("Luister naar NPO Radio 2", "", false),
            ("NPO Radio 24", "", false),
            ("NPO Radio 2 Soul", "", false),
            ("NPO Radio 2", "", false),
        ];
        let expected = [
            "NPO Radio 2",
            "NPO Radio 2 Soul",
            "Luister naar NPO Radio 2",
            "Radio 2 van de NPO",
            "Iets anders",
            "NPO Radio 24",
        ];
        assert_eq!(order("npo radio 2", found), expected);
    }

    #[test]
    fn podcasts_come_after_the_same_name_but_before_a_worse_match() {
        let mut found =
            vec![("Top 2000", "podcast", true), ("Top 2000 hits", "", false), ("Top 2000", "zender", false)];
        sort(&mut found, "top 2000", |&t| t);
        assert_eq!(found.iter().map(|f| f.1).collect::<Vec<_>>(), ["zender", "podcast", ""]);
    }

    #[test]
    fn spelling_and_artist_do_not_get_in_the_way() {
        assert_eq!(order("beyonce", vec![("Beyond", "", false), ("Beyoncé", "", false)])[0], "Beyoncé");
        assert_eq!(order("npo radio2", vec![("NPO Radio", "", false), ("NPO Radio 2", "", false)])[0], "NPO Radio 2");
        assert_eq!(order("adele hello", vec![("Hello", "Ander", false), ("Hello!", "Adele", false)])[0], "Hello!");
    }

    #[test]
    fn equal_matches_keep_their_order() {
        assert_eq!(order("x", vec![("x b", "", false), ("x a", "", false)]), ["x b", "x a"]);
    }
}
