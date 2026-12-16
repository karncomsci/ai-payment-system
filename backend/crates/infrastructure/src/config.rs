use std::{env, error::Error, fmt};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineMode {
    Fixtures,
    Real,
}

impl LineMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fixtures => "fixtures",
            Self::Real => "real",
        }
    }
}

/// Server configuration guard: enforces mock payments & mock LLM while allowing
/// `LINE_MODE=fixtures` (default for local/CI) or `LINE_MODE=real` (authorized test OA channel).
#[derive(Debug)]
pub struct Config {
    line_mode: LineMode,
}

impl Config {
    /// Validate server settings before initializing any provider.
    pub fn from_env() -> Result<Self, ConfigError> {
        require_value(
            "PAYMENT_LIVE_ENABLED",
            env::var("PAYMENT_LIVE_ENABLED"),
            "false",
        )?;
        let line_mode = parse_line_mode(env::var("LINE_MODE"), |name| env::var(name).ok())?;
        Self::load(
            line_mode,
            env::var("PAYMENT_MODE"),
            env::var("LLM_PROVIDER"),
        )
    }

    pub fn line_mode(&self) -> LineMode {
        self.line_mode
    }

    fn load(
        line_mode: LineMode,
        payment_mode: Result<String, env::VarError>,
        llm_provider: Result<String, env::VarError>,
    ) -> Result<Self, ConfigError> {
        require_value("PAYMENT_MODE", payment_mode, "mock")?;
        require_value("LLM_PROVIDER", llm_provider, "mock")?;
        Ok(Self { line_mode })
    }
}

fn parse_line_mode<F>(
    value: Result<String, env::VarError>,
    lookup: F,
) -> Result<LineMode, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    match value {
        Err(env::VarError::NotPresent) => Ok(LineMode::Fixtures),
        Ok(v) if v == "fixtures" => Ok(LineMode::Fixtures),
        Ok(v) if v == "real" => {
            for required in [
                "LINE_CHANNEL_SECRET",
                "LINE_CHANNEL_ACCESS_TOKEN",
                "LINE_DESTINATION",
                "LINE_LOGIN_CHANNEL_ID",
            ] {
                let present = lookup(required).is_some_and(|val| !val.trim().is_empty());
                if !present {
                    return Err(ConfigError {
                        setting: required,
                        allowed: "non-empty server secret when LINE_MODE=real",
                    });
                }
            }
            Ok(LineMode::Real)
        }
        _ => Err(ConfigError {
            setting: "LINE_MODE",
            allowed: "fixtures or real",
        }),
    }
}

fn require_value(
    setting: &'static str,
    value: Result<String, env::VarError>,
    allowed: &'static str,
) -> Result<(), ConfigError> {
    match value {
        Err(env::VarError::NotPresent) => Ok(()),
        Ok(value) if value == allowed => Ok(()),
        _ => Err(ConfigError { setting, allowed }),
    }
}

#[derive(Debug)]
pub struct ConfigError {
    pub setting: &'static str,
    pub allowed: &'static str,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} must be set to {} for this build",
            self.setting, self.allowed
        )
    }
}

impl Error for ConfigError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_mock_when_settings_are_absent() {
        assert!(
            Config::load(
                LineMode::Fixtures,
                Err(env::VarError::NotPresent),
                Err(env::VarError::NotPresent)
            )
            .is_ok()
        );
    }

    #[test]
    fn accepts_explicit_mock_configuration() {
        assert!(Config::load(LineMode::Fixtures, Ok("mock".into()), Ok("mock".into())).is_ok());
    }

    #[test]
    fn rejects_live_payments_and_other_payment_modes() {
        for mode in ["live", "sandbox", "", "MOCK"] {
            let error =
                Config::load(LineMode::Fixtures, Ok(mode.into()), Ok("mock".into())).unwrap_err();
            assert_eq!(
                error.to_string(),
                "PAYMENT_MODE must be set to mock for this build"
            );
        }
    }

    #[test]
    fn rejects_external_llm_configuration_without_logging_its_value() {
        let error = Config::load(
            LineMode::Fixtures,
            Ok("mock".into()),
            Ok("unexpected-provider".into()),
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "LLM_PROVIDER must be set to mock for this build"
        );
    }

    #[test]
    fn real_line_mode_requires_all_server_credentials() {
        let missing = parse_line_mode(Ok("real".into()), |_| None).unwrap_err();
        assert_eq!(missing.setting, "LINE_CHANNEL_SECRET");

        let ok = parse_line_mode(Ok("real".into()), |key| match key {
            "LINE_CHANNEL_SECRET" => Some("secret".into()),
            "LINE_CHANNEL_ACCESS_TOKEN" => Some("token".into()),
            "LINE_DESTINATION" => Some("U1234567890abcdef1234567890abcdef".into()),
            "LINE_LOGIN_CHANNEL_ID" => Some("2000000001".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(ok, LineMode::Real);
    }
}
