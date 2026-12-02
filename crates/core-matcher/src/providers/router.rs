//! Failover router across configured vision and translation targets.

use std::collections::HashMap;

use super::gemini::GeminiProvider;
use super::opencode_zen::OpenCodeZenProvider;
use super::{
    key_present, ModelTarget, ProviderError, ProviderKind, RouterConfig, VisionProvider,
};
use crate::{LocalizedSummary, MatcherError, StripExtraction};

#[derive(Debug, Clone)]
pub struct ProviderOutcome {
    pub provider: String,
    pub model: String,
    pub fallback_attempts: u8,
}

pub struct ProviderRouter {
    config: RouterConfig,
    clients: HashMap<ProviderKind, Box<dyn VisionProvider>>,
}

fn record_failure(
    failures: &mut Vec<String>,
    auth: &mut usize,
    rate: &mut usize,
    vision: &mut usize,
    retry: &mut u64,
    target: &ModelTarget,
    error: &ProviderError,
) {
    if matches!(error, ProviderError::Auth(_)) {
        *auth += 1;
    }
    if matches!(error, ProviderError::VisionNotSupported(_)) {
        *vision += 1;
    }
    if let ProviderError::RateLimited { retry_after_secs } = error {
        *rate += 1;
        *retry = (*retry).max(*retry_after_secs);
    }
    failures.push(format!("{}:{}: {}", target.provider.as_str(), target.model, error));
}

fn finish(
    failures: Vec<String>,
    configured: usize,
    auth: usize,
    rate: usize,
    vision: usize,
    retry: u64,
) -> MatcherError {
    if configured == 0 {
        MatcherError::NoProviderConfigured
    } else if vision == configured {
        MatcherError::VisionNotSupported(failures.join("; "))
    } else if auth == configured {
        MatcherError::AuthFailed(failures.join("; "))
    } else if rate == configured {
        MatcherError::RateLimited {
            retry_after_secs: retry,
        }
    } else {
        MatcherError::ProviderExhausted(failures.join("; "))
    }
}

impl ProviderRouter {
    pub fn new(config: RouterConfig) -> Self {
        let mut clients: HashMap<ProviderKind, Box<dyn VisionProvider>> = HashMap::new();
        if key_present(&config.gemini_api_key) {
            if let Ok(provider) = GeminiProvider::new(
                config.gemini_api_key.clone().unwrap_or_default(),
                config.request_timeout_secs,
            ) {
                clients.insert(ProviderKind::Gemini, Box::new(provider));
            }
        }
        if key_present(&config.opencode_api_key) {
            if let Ok(provider) = OpenCodeZenProvider::new(
                config.opencode_api_key.clone().unwrap_or_default(),
                config.opencode_base_url.clone(),
                config.request_timeout_secs,
            ) {
                clients.insert(ProviderKind::OpenCodeZen, Box::new(provider));
            }
        }
        Self { config, clients }
    }

    pub fn config(&self) -> &RouterConfig {
        &self.config
    }

    #[cfg(test)]
    fn with_client(mut self, kind: ProviderKind, client: Box<dyn VisionProvider>) -> Self {
        self.clients.insert(kind, client);
        self
    }

    pub async fn extract(
        &self,
        images: &[crate::image_prep::PreparedImage],
    ) -> Result<(StripExtraction, ProviderOutcome), MatcherError> {
        let mut failures = Vec::new();
        let mut configured = 0;
        let mut auth = 0;
        let mut rate = 0;
        let mut vision = 0;
        let mut retry = 60_u64;

        for target in &self.config.route_order {
            let Some(client) = self.clients.get(&target.provider) else {
                continue;
            };
            configured += 1;
            match client.extract_strip(images, &target.model).await {
                Ok(extraction) => {
                    return Ok((
                        extraction,
                        ProviderOutcome {
                            provider: target.provider.as_str().to_string(),
                            model: target.model.clone(),
                            fallback_attempts: failures.len() as u8,
                        },
                    ));
                }
                Err(error) => {
                    record_failure(
                        &mut failures,
                        &mut auth,
                        &mut rate,
                        &mut vision,
                        &mut retry,
                        target,
                        &error,
                    );
                }
            }
        }

        Err(finish(failures, configured, auth, rate, vision, retry))
    }

    pub async fn translate(
        &self,
        category: &str,
        use_en: &str,
        target_lang: &str,
    ) -> Result<(LocalizedSummary, ProviderOutcome), MatcherError> {
        let mut failures = Vec::new();
        let mut configured = 0;
        let mut auth = 0;
        let mut rate = 0;
        let mut vision = 0;
        let mut retry = 60_u64;

        for target in &self.config.translation_order {
            let Some(client) = self.clients.get(&target.provider) else {
                continue;
            };
            configured += 1;
            match client
                .translate_summary(category, use_en, target_lang, &target.model)
                .await
            {
                Ok(summary) => {
                    return Ok((
                        summary,
                        ProviderOutcome {
                            provider: target.provider.as_str().to_string(),
                            model: target.model.clone(),
                            fallback_attempts: failures.len() as u8,
                        },
                    ));
                }
                Err(error) => {
                    record_failure(
                        &mut failures,
                        &mut auth,
                        &mut rate,
                        &mut vision,
                        &mut retry,
                        target,
                        &error,
                    );
                }
            }
        }

        Err(finish(failures, configured, auth, rate, vision, retry))
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;

    struct MockProvider {
        fail_with: Option<ProviderError>,
        fail_model: Option<String>,
    }

    impl MockProvider {
        fn failing(error: ProviderError) -> Self {
            Self {
                fail_with: Some(error),
                fail_model: None,
            }
        }

        fn failing_model(model: &str, error: ProviderError) -> Self {
            Self {
                fail_with: Some(error),
                fail_model: Some(model.to_string()),
            }
        }

        fn ok_extraction() -> StripExtraction {
            StripExtraction {
                brand_text: Some("Telma 40".to_string()),
                composition_text: Some("Telmisartan 40mg".to_string()),
                quality_issue: "none".to_string(),
                confidence: 0.95,
                is_cut_or_partial: false,
                salt_text: None,
                strengths: Vec::new(),
            }
        }
    }

    #[async_trait]
    impl VisionProvider for MockProvider {
        async fn extract_strip(
            &self,
            _images: &[crate::image_prep::PreparedImage],
            model: &str,
        ) -> Result<StripExtraction, ProviderError> {
            if let Some(fail_model) = &self.fail_model {
                if fail_model == model {
                    return Err(self.fail_with.clone().unwrap());
                }
                return Ok(Self::ok_extraction());
            }
            if let Some(error) = &self.fail_with {
                return Err(error.clone());
            }
            Ok(Self::ok_extraction())
        }

        async fn translate_summary(
            &self,
            _category: &str,
            _use_en: &str,
            _target_lang: &str,
            model: &str,
        ) -> Result<LocalizedSummary, ProviderError> {
            if self.fail_model.as_deref() == Some(model) {
                return Err(self.fail_with.clone().unwrap());
            }
            Ok(LocalizedSummary {
                text: "अच्छा".to_string(),
            })
        }
    }

    fn config_with_both_keys() -> RouterConfig {
        RouterConfig::gemini_first(Some("g".into()), Some("z".into()))
    }

    #[tokio::test]
    async fn skips_providers_without_api_keys() {
        let mut config = RouterConfig::gemini_first(None, Some("z".into()));
        config.route_order = vec![
            ModelTarget::new(ProviderKind::Gemini, "gemini-3.5-flash-lite"),
            ModelTarget::new(ProviderKind::OpenCodeZen, "deepseek-v4.1-flash-free"),
        ];
        let router = ProviderRouter::new(config)
            .with_client(ProviderKind::OpenCodeZen, Box::new(MockProvider {
                fail_with: None,
                fail_model: None,
            }));
        let (_, outcome) = router.extract(&[]).await.unwrap();
        assert_eq!(outcome.provider, "opencode_zen");
        assert_eq!(outcome.fallback_attempts, 0);
    }

    #[tokio::test]
    async fn gemini_429_falls_back_to_deepseek() {
        let mut config = config_with_both_keys();
        config.route_order = vec![
            ModelTarget::new(ProviderKind::Gemini, "gemini-3.5-flash-lite"),
            ModelTarget::new(ProviderKind::OpenCodeZen, "deepseek-v4.1-flash-free"),
        ];
        let router = ProviderRouter::new(config)
            .with_client(
                ProviderKind::Gemini,
                Box::new(MockProvider::failing(ProviderError::RateLimited {
                    retry_after_secs: 12,
                })),
            )
            .with_client(
                ProviderKind::OpenCodeZen,
                Box::new(MockProvider {
                    fail_with: None,
                    fail_model: None,
                }),
            );
        let (_, outcome) = router.extract(&[]).await.unwrap();
        assert_eq!(outcome.provider, "opencode_zen");
        assert_eq!(outcome.model, "deepseek-v4.1-flash-free");
        assert_eq!(outcome.fallback_attempts, 1);
    }

    #[tokio::test]
    async fn zen_404_falls_back_to_hy4() {
        let mut config = config_with_both_keys();
        config.route_order = vec![
            ModelTarget::new(ProviderKind::OpenCodeZen, "deepseek-v4.1-flash-free"),
            ModelTarget::new(ProviderKind::OpenCodeZen, "hy4-flash-free"),
        ];
        let router = ProviderRouter::new(config).with_client(
            ProviderKind::OpenCodeZen,
            Box::new(MockProvider::failing_model(
                "deepseek-v4.1-flash-free",
                ProviderError::Http(404, "rotated".to_string()),
            )),
        );
        let (_, outcome) = router.extract(&[]).await.unwrap();
        assert_eq!(outcome.provider, "opencode_zen");
        assert_eq!(outcome.model, "hy4-flash-free");
        assert_eq!(outcome.fallback_attempts, 1);
    }

    #[tokio::test]
    async fn all_auth_failures_become_auth_failed() {
        let mut config = config_with_both_keys();
        config.route_order = vec![
            ModelTarget::new(ProviderKind::Gemini, "gemini-3.5-flash-lite"),
            ModelTarget::new(ProviderKind::OpenCodeZen, "deepseek-v4.1-flash-free"),
        ];
        let router = ProviderRouter::new(config)
            .with_client(
                ProviderKind::Gemini,
                Box::new(MockProvider::failing(ProviderError::Auth(401))),
            )
            .with_client(
                ProviderKind::OpenCodeZen,
                Box::new(MockProvider::failing(ProviderError::Auth(403))),
            );
        assert!(matches!(
            router.extract(&[]).await,
            Err(MatcherError::AuthFailed(_))
        ));
    }

    #[tokio::test]
    async fn no_keys_means_no_provider_configured() {
        let router = ProviderRouter::new(RouterConfig::default());
        assert!(matches!(
            router.extract(&[]).await,
            Err(MatcherError::NoProviderConfigured)
        ));
    }
}
