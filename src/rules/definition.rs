use super::*;

impl Definition {
    pub(super) fn boundary(
        id: String,
        include: Vec<String>,
        pattern: String,
        reason: String,
        fix: String,
    ) -> Self {
        Self {
            id,
            include,
            pattern,
            reason,
            fix,
            kind: Kind::Boundary,
            production_only: false,
            exclude: vec![],
            utility: None,
            origin: None,
            severity: None,
            from: None,
            symbol: None,
            target: None,
            argument_from: None,
            argument_symbols: vec![],
            properties: vec![],
            max: None,
        }
    }
    pub(super) fn prepare(&mut self) -> Result<(), String> {
        let module = self.from.as_deref().unwrap_or_default();
        let symbol = self.symbol.as_deref().unwrap_or_default();
        let invalid = || format!("{}: invalid options for this rule kind", self.id);
        if (self.kind == Kind::Comment || self.kind == Kind::ObjectShape)
            && (self.from.is_some() || self.symbol.is_some())
        {
            return Err(invalid());
        }
        if self.max.is_some() != (self.kind == Kind::MaxBranches) {
            return Err(format!(
                "{}: max is required for max-branches and rejected for other kinds",
                self.id
            ));
        }
        if self
            .target
            .as_deref()
            .is_some_and(|t| t != "class-property" || self.kind != Kind::RequireDecorator)
            || (!self.properties.is_empty()
                && !matches!(self.kind, Kind::ObjectShape | Kind::RequireUtility))
            || ((self.argument_from.is_some() || !self.argument_symbols.is_empty())
                && (self.kind != Kind::RequireExtends
                    || self.argument_from.is_none()
                    || self.argument_symbols.is_empty()))
            || self.properties.iter().any(|p| p.trim().is_empty())
        {
            return Err(invalid());
        }
        let defaults = match self.kind {
            Kind::PublicEntrypoint | Kind::IsolateFeatures => {
                if module
                    .split('/')
                    .any(|s| matches!(s, "" | "." | "..") || s.contains(['*', '\\', ':']))
                    || self.symbol.is_some()
                    || !self.pattern.is_empty()
                {
                    return Err(invalid());
                }
                self.pattern = ".*".into();
                if self.kind == Kind::PublicEntrypoint {
                    (
                        "A different module owns this private path.".into(),
                        "Import from the feature root or its index.".into(),
                    )
                } else {
                    (
                        "This feature depends directly on a sibling.".into(),
                        "Use a shared contract outside the feature tree.".into(),
                    )
                }
            }
            Kind::SelfAssertion | Kind::MockSubject => {
                if self.from.is_some() || self.symbol.is_some() || !self.pattern.is_empty() {
                    return Err(invalid());
                }
                self.pattern = ".*".into();
                if self.kind == Kind::SelfAssertion {
                    (
                        "The test compares the same expression twice.".into(),
                        "Assert an independently computed result or a known expected value.".into(),
                    )
                } else {
                    (
                        "The assertion calls a mock directly.".into(),
                        "Call the real subject and mock its dependency instead.".into(),
                    )
                }
            }
            Kind::ForbidCall
            | Kind::ForbidImport
            | Kind::RequireExtends
            | Kind::RequireDecorator => {
                if module.trim().is_empty()
                    || (matches!(self.kind, Kind::ForbidCall | Kind::RequireExtends)
                        && symbol.trim().is_empty())
                {
                    return Err(invalid());
                }
                if matches!(self.kind, Kind::ForbidCall | Kind::ForbidImport) {
                    if !self.pattern.is_empty() {
                        return Err(invalid());
                    }
                    let key = if self.kind == Kind::ForbidImport {
                        if self.symbol.is_some() {
                            return Err(invalid());
                        }
                        module.to_owned()
                    } else {
                        format!("{module}#{symbol}")
                    };
                    self.pattern = format!("^{}$", regex::escape(&key));
                    (
                        format!("{} forbids {key} here.", self.id),
                        format!("Remove this dependency on {key}."),
                    )
                } else {
                    if self.pattern.is_empty() {
                        self.pattern = ".*".into()
                    }
                    let action = if self.kind == Kind::RequireDecorator {
                        "Decorate this property with"
                    } else {
                        "Extend the result of"
                    };
                    (
                        format!("Missing required binding from {module}."),
                        format!("{action} {symbol} from {module}."),
                    )
                }
            }
            Kind::RequireUtility => {
                if module.trim().is_empty() || symbol.trim().is_empty() || self.pattern.is_empty() {
                    return Err(invalid());
                }
                (
                    format!("Expected {symbol} at this call."),
                    format!("Use {symbol} from {module}."),
                )
            }
            Kind::ObjectShape if !self.properties.is_empty() => {
                if !self.pattern.is_empty() {
                    return Err(invalid());
                }
                self.pattern = ".*".into();
                (
                    format!("Object includes {}.", self.properties.join(", ")),
                    "Check for an existing utility.".into(),
                )
            }
            Kind::MaxBranches => {
                if self.from.is_some() || self.symbol.is_some() || !self.pattern.is_empty() {
                    return Err(invalid());
                }
                self.pattern = ".*".into();
                (
                    "This function makes too many decisions.".into(),
                    "Split responsibilities into smaller functions.".into(),
                )
            }
            Kind::Comment => {
                if self.pattern.is_empty() {
                    self.pattern = ".*".into()
                }
                (
                    "Comments are restricted here.".into(),
                    "Express the intent with names.".into(),
                )
            }
            _ => {
                if self.from.is_some() || self.symbol.is_some() {
                    return Err(invalid());
                }
                return Ok(());
            }
        };
        if self.reason.is_empty() {
            self.reason = defaults.0
        }
        if self.fix.is_empty() {
            self.fix = defaults.1
        }
        Ok(())
    }
}
