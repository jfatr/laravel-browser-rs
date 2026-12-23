use regex::Regex;

/// The text a [`MobileLocator`](crate::MobileLocator) looks for: a string, or a [`Regex`] that
/// matches some part of it. Runs of white space, such as the narrow ones in an amount, count as
/// one space.
#[derive(Debug, Clone)]
pub struct TextPattern(Kind);

#[derive(Debug, Clone)]
enum Kind {
    Text(String),
    Regex(Regex),
}

impl TextPattern {
    /// Whether `text` is the string, or matches the regular expression.
    pub(super) fn is(&self, text: &str) -> bool {
        let text = one_line(text);
        match &self.0 {
            Kind::Text(expected) => text == *expected,
            Kind::Regex(regex) => regex.is_match(&text),
        }
    }

    /// Whether `text` contains the string, or matches the regular expression.
    pub(super) fn is_in(&self, text: &str) -> bool {
        let text = one_line(text);
        match &self.0 {
            Kind::Text(expected) => text.contains(expected),
            Kind::Regex(regex) => regex.is_match(&text),
        }
    }

    /// Like [`is_in`](Self::is_in), whatever the case of the string.
    pub(super) fn is_in_any_case(&self, text: &str) -> bool {
        match &self.0 {
            Kind::Text(expected) => one_line(text)
                .to_lowercase()
                .contains(&expected.to_lowercase()),
            Kind::Regex(_) => self.is_in(text),
        }
    }
}

impl std::fmt::Display for TextPattern {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Kind::Text(text) => write!(formatter, "{text:?}"),
            Kind::Regex(regex) => write!(formatter, "/{regex}/"),
        }
    }
}

impl From<&str> for TextPattern {
    fn from(text: &str) -> Self {
        Self(Kind::Text(one_line(text)))
    }
}

impl From<&String> for TextPattern {
    fn from(text: &String) -> Self {
        text.as_str().into()
    }
}

impl From<String> for TextPattern {
    fn from(text: String) -> Self {
        text.as_str().into()
    }
}

impl From<Regex> for TextPattern {
    fn from(regex: Regex) -> Self {
        Self(Kind::Regex(regex))
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_string_is_the_whole_text_and_a_regex_some_of_it() {
        let text = TextPattern::from("Save");
        assert!(text.is(" Save\n") && !text.is("Save draft") && !text.is("save"));
        assert!(text.is_in("Save draft") && !text.is_in("save draft"));
        assert!(text.is_in_any_case("Don't save") && !text.is_in_any_case("Sa ve"));
        let regex = TextPattern::from(Regex::new("^Save").unwrap());
        assert!(regex.is("Save draft") && !regex.is("Don't Save"));
    }

    #[test]
    fn an_amount_matches_whatever_space_it_has() {
        assert!(TextPattern::from("12,50 €").is("12,50\u{a0}€"));
        assert!(TextPattern::from("12,50\u{202f}€").is("12,50 €"));
    }
}
