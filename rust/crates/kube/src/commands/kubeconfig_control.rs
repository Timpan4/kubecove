//! The server's own account, read from the operator's kubeconfig (ADR 0056).
use super::kubeconfig::{Fallback, KubeconfigSource};
use crate::models::{AppError, AppErrorKind};
use kube::{Config, config::KubeConfigOptions};

impl KubeconfigSource {
    /// The server account's own connection, for the internal control client only. It ignores
    /// the credential mode, and refuses plugins and configured impersonation (ADR 0056).
    pub(crate) async fn control_config(
        &self,
        context: Option<&str>,
    ) -> Result<(Config, String), AppError> {
        let kubeconfig = self.read_kubeconfig_files(Fallback::Refuse)?.kubeconfig;
        let context = context
            .or(kubeconfig.current_context.as_deref())
            .filter(|context| !context.is_empty())
            .ok_or_else(|| {
                AppError::new(
                    "the server's kubeconfig has no current context",
                    AppErrorKind::Kubeconfig,
                )
            })?
            .to_owned();
        let options = KubeConfigOptions {
            context: Some(context.clone()),
            ..Default::default()
        };
        let mut config = Config::from_custom_kubeconfig(kubeconfig, &options)
            .await
            .map_err(AppError::from)?;
        super::helpers::impersonation::configure_server_account(&mut config)?;
        Ok((config, context))
    }
}
