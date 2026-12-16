use std::{env, error::Error, fmt};

/// This workspace starts with mock payment and a mock LLM.
#[derive(Debug)]
pub struct Config {
    _mock_only: (),
}

impl Config {
    /// Validate server settings before initializing any provider.
    pub fn from_env() -> Result<Self, ConfigError> {
        require_value(
            "PAYMENT_LIVE_ENABLED",
            env::var("PAYMENT_LIVE_ENABLED"),
            "false",
        )?;
        require_value("LINE_MODE", env::var("LINE_MODE"), "fixtures")?;
        Self::load(env::var("PAYMENT_MODE"), env::var("LLM_PROVIDER"))
    }

    fn load(
        payment_mode: Result<String, env::VarError>,
        llm_provider: Result<String, env::VarError>,
    ) -> Result<Self, ConfigError> {
        require_value("PAYMENT_MODE", payment_mode, "mock")?;
        require_value("LLM_PROVIDER", llm_provider, "mock")?;
        Ok(Self { _mock_only: () })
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
    setting: &'static str,
    allowed: &'static str,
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
                Err(env::VarError::NotPresent),
                Err(env::VarError::NotPresent)
            )
            .is_ok()
        );
    }

    #[test]
    fn accepts_explicit_mock_configuration() {
        assert!(Config::load(Ok("mock".into()), Ok("mock".into())).is_ok());
    }

    #[test]
    fn rejects_live_payments_and_other_payment_modes() {
        for mode in ["live", "sandbox", "", "MOCK"] {
            let error = Config::load(Ok(mode.into()), Ok("mock".into())).unwrap_err();
            assert_eq!(
                error.to_string(),
                "PAYMENT_MODE must be set to mock for this build"
            );
        }
    }

    #[test]
    fn rejects_external_llm_configuration_without_logging_its_value() {
        let error = Config::load(Ok("mock".into()), Ok("unexpected-provider".into())).unwrap_err();
        assert_eq!(
            error.to_string(),
            "LLM_PROVIDER must be set to mock for this build"
        );
    }
}
