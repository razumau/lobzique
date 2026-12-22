//! Resolving URI references: RFC 3986, section 5.2.

#[derive(Clone, Copy)]
struct Uri<'a> {
    scheme: Option<&'a str>,
    authority: Option<&'a str>,
    path: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

impl Uri<'_> {
    /// Splits as the regular expression of appendix B does, so nothing is
    /// invalid.
    fn parse(uri: &str) -> Uri<'_> {
        let (rest, fragment) = split(uri, '#');
        let (rest, query) = split(rest, '?');
        let (scheme, rest) = match rest.split_once(':') {
            Some((scheme, rest)) if !scheme.is_empty() && !scheme.contains('/') => {
                (Some(scheme), rest)
            }
            _ => (None, rest),
        };
        let (authority, path) = match rest.strip_prefix("//") {
            Some(rest) => {
                let end = rest.find('/').unwrap_or(rest.len());
                (Some(&rest[..end]), &rest[end..])
            }
            None => (None, rest),
        };
        Uri {
            scheme,
            authority,
            path,
            query,
            fragment,
        }
    }
}

fn split(text: &str, separator: char) -> (&str, Option<&str>) {
    match text.split_once(separator) {
        Some((before, after)) => (before, Some(after)),
        None => (text, None),
    }
}

/// `reference` against `base`. No reference is `base` as it is.
pub(super) fn resolve(reference: Option<&str>, base: &str) -> String {
    let Some(text) = reference else {
        return base.to_owned();
    };
    let reference = Uri::parse(text);
    if reference.scheme.is_some() {
        return text.to_owned();
    }
    let base = Uri::parse(base);
    let mut path = String::new();
    let mut target = Uri {
        scheme: base.scheme,
        path: "",
        ..reference
    };
    if reference.authority.is_some() || reference.path.starts_with('/') {
        path = without_dot_segments(reference.path);
    } else if reference.path.is_empty() {
        path.push_str(base.path);
        target.query = reference.query.or(base.query);
    } else {
        if base.authority.is_some() && base.path.is_empty() {
            path.push('/');
        }
        let directory = base.path.rfind('/').map_or(0, |slash| slash + 1);
        path.push_str(&base.path[..directory]);
        path.push_str(reference.path);
        path = without_dot_segments(&path);
    }
    target.authority = reference.authority.or(base.authority);
    target.path = &path;
    recompose(target)
}

fn without_dot_segments(path: &str) -> String {
    let (root, relative) = match path.strip_prefix('/') {
        Some(relative) => ("/", relative),
        None => ("", path),
    };
    let mut segments: Vec<&str> = Vec::new();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        let is_last = parts.peek().is_none();
        match part {
            "." => {}
            ".." if segments.last().is_some_and(|&last| last != "..") => {
                segments.pop();
            }
            // Above the root there is nothing; above a relative path there may be.
            ".." if root.is_empty() => segments.push(part),
            ".." => {}
            _ => {
                segments.push(part);
                continue;
            }
        }
        if is_last {
            segments.push("");
        }
    }
    format!("{root}{}", segments.join("/"))
}

fn recompose(uri: Uri<'_>) -> String {
    let mut out = String::new();
    if let Some(scheme) = uri.scheme {
        out.extend([scheme, ":"]);
    }
    if let Some(authority) = uri.authority {
        out.extend(["//", authority]);
    }
    out.push_str(uri.path);
    if let Some(query) = uri.query {
        out.extend(["?", query]);
    }
    if let Some(fragment) = uri.fragment {
        out.extend(["#", fragment]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn the_examples_of_rfc_3986() {
        for (reference, expected) in [
            ("g:h", "g:h"),
            ("g", "http://a/b/c/g"),
            ("./g", "http://a/b/c/g"),
            ("g/", "http://a/b/c/g/"),
            ("/g", "http://a/g"),
            ("//g", "http://g"),
            ("?y", "http://a/b/c/d;p?y"),
            ("g?y", "http://a/b/c/g?y"),
            ("#s", "http://a/b/c/d;p?q#s"),
            ("g?y#s", "http://a/b/c/g?y#s"),
            (";x", "http://a/b/c/;x"),
            ("", "http://a/b/c/d;p?q"),
            (".", "http://a/b/c/"),
            ("./", "http://a/b/c/"),
            ("..", "http://a/b/"),
            ("../g", "http://a/b/g"),
            ("../..", "http://a/"),
            ("../../../g", "http://a/g"),
            ("/./g", "http://a/g"),
            ("/../g", "http://a/g"),
            ("g.", "http://a/b/c/g."),
            ("..g", "http://a/b/c/..g"),
            ("./g/.", "http://a/b/c/g/"),
            ("g/../h", "http://a/b/c/h"),
            ("g?y/../x", "http://a/b/c/g?y/../x"),
        ] {
            let resolved = resolve(Some(reference), "http://a/b/c/d;p?q");
            assert_eq!(resolved, expected, "{reference}");
        }
    }

    #[test]
    fn a_base_can_be_a_file_name() {
        assert_eq!(resolve(Some("b.xml"), "dir/a.xml"), "dir/b.xml");
        assert_eq!(resolve(Some("b.xml"), "a.xml"), "b.xml");
        assert_eq!(resolve(Some("../b.xml"), "a.xml"), "../b.xml");
        assert_eq!(resolve(None, "a.xml"), "a.xml");
        assert_eq!(resolve(Some("b"), "http://a"), "http://a/b");
    }
}
