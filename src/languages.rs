use std::path::Path;

mod grammar;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Language {
    JavaScript,
    Rust,
    Python,
    Go,
}

impl Language {
    pub(crate) fn detect(path: &Path) -> Option<Self> {
        Some(match path.extension()?.to_str()? {
            "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" => Self::JavaScript,
            "rs" => Self::Rust,
            "py" | "pyi" => Self::Python,
            "go" => Self::Go,
            _ => return None,
        })
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::JavaScript => "js_ts",
            Self::Rust => "rust",
            Self::Python => "python",
            Self::Go => "go",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Comment,
    Function,
    Import,
    Call,
    Literal,
}

pub(crate) struct Fact {
    pub kind: Kind,
    pub text: String,
    pub line: usize,
    pub column: usize,
}

pub(crate) fn parse(path: &str, source: &str) -> Result<Vec<Fact>, String> {
    let language =
        Language::detect(Path::new(path)).ok_or_else(|| format!("{path}: unsupported source"))?;
    grammar::extract(language, source).map_err(|e| format!("{path}: {e}"))
}

pub(crate) fn module(path: &str, spec: &str, policy: &crate::Policy) -> String {
    let target = match Language::detect(Path::new(path)) {
        Some(Language::Rust) => {
            let root = path
                .rsplit_once("/src/")
                .map_or("src".into(), |(p, _)| format!("{p}/src"));
            let target = spec.replace("::", "/");
            if let Some(rest) = target.strip_prefix("crate/") {
                format!("{root}/{rest}")
            } else {
                target
            }
        }
        Some(Language::Python) => {
            let dots = spec.len() - spec.trim_start_matches('.').len();
            let name = spec[dots..].replace('.', "/");
            match dots {
                0 => name,
                1 => format!("./{name}"),
                _ => format!("{}{name}", "../".repeat(dots - 1)),
            }
        }
        _ => spec.to_owned(),
    };
    crate::rules::patterns::module_path(path, &target, &policy.aliases)
}
