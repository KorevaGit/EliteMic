//! The channel over HTTPS with the Basic pair, on every platform.

use std::fs;
use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};

use crate::run::Channel;

pub struct Https {
    agent: ureq::Agent,
    authorization: String,
}

impl Https {
    pub fn new(user: &str, password: &str) -> Self {
        use base64::Engine;
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30 * 60)))
            .timeout_connect(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .https_only(true)
            // The system's certificate store (ca-certificates), as curl and apt use it.
            .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
            .build()
            .new_agent();
        let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        Self { agent, authorization: format!("Basic {token}") }
    }

    fn fetch(&self, url: &str) -> Result<ureq::http::Response<ureq::Body>> {
        self.agent.get(url).header("Authorization", &self.authorization).call().map_err(|e| anyhow!("канал недоступен: {e}"))
    }
}

impl Channel for Https {
    fn get(&self, url: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        let response = self.fetch(url)?;
        match response.status().as_u16() {
            404 => Ok(None),
            200 => Ok(Some(response.into_body().into_with_config().limit(limit).read_to_vec().map_err(|e| anyhow!("манифест: {e}"))?)),
            code => bail!("канал ответил {code}"),
        }
    }

    fn download(&self, url: &str, to: &Path, limit: u64) -> Result<()> {
        let response = self.fetch(url)?;
        let code = response.status().as_u16();
        if code != 200 {
            bail!("пакет: ответ {code}");
        }
        let mut reader = response.into_body().into_with_config().limit(limit).reader();
        let mut file = fs::File::create(to)?;
        std::io::copy(&mut reader, &mut file).map_err(|e| anyhow!("пакет больше заявленного или оборван: {e}"))?;
        Ok(())
    }
}
