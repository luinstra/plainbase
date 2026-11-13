//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/PageRepresentation.kt`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageRepresentation {
    Json,
    Html,
    Markdown,
}

impl PageRepresentation {
    pub fn r#type(self) -> &'static str {
        match self {
            Self::Json => "application",
            Self::Html | Self::Markdown => "text",
        }
    }

    pub fn subtype(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Html => "html",
            Self::Markdown => "markdown",
        }
    }

    // hazard 3: Kotlin's parameter map has stable iteration order; a slice preserves that order.
    pub fn parameters(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Json => &[],
            Self::Html | Self::Markdown => &[("charset", "utf-8")],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn representation_media_types_and_parameters_are_exact() {
        assert_eq!(PageRepresentation::Json.r#type(), "application");
        assert_eq!(PageRepresentation::Json.subtype(), "json");
        assert!(PageRepresentation::Json.parameters().is_empty());
        assert_eq!(PageRepresentation::Html.r#type(), "text");
        assert_eq!(PageRepresentation::Html.subtype(), "html");
        assert_eq!(PageRepresentation::Markdown.r#type(), "text");
        assert_eq!(PageRepresentation::Markdown.subtype(), "markdown");
        assert_eq!(
            PageRepresentation::Html.parameters(),
            &[("charset", "utf-8")]
        );
        assert_eq!(
            PageRepresentation::Markdown.parameters(),
            &[("charset", "utf-8")]
        );
    }
}
