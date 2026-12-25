//! Historical metrics and cost from external providers (ADRs 0052 and 0053), exported from
//! `tauri-dev-mock-external-metrics.ts`. `configure` selects the scripted state, and saving and
//! removing change its providers as the mock does.
use super::super::*;
use kubecove_lib::models::{
    CostAllocation, CostAllocationRequest, ExternalProviderAuth, ExternalProviderCheck,
    ExternalProviderEndpoint, ExternalProviderKind, ExternalProviderList, ExternalProviderProfile,
    ExternalProviderRequest, ExternalProviderSaveRequest, MetricHistory, MetricHistoryRequest,
};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExternalMetricsFixture {
    states: Vec<StateAnswers>,
    #[serde(skip)]
    current: Mutex<Current>,
}

/// Starts as the mock does: no provider.
#[derive(Default)]
struct Current {
    state: Option<String>,
    providers: Vec<ExternalProviderProfile>,
    /// History and cost queries since the last setup.
    queries: u64,
    saved: usize,
}

#[derive(Deserialize)]
struct StateAnswers {
    state: String,
    list: ExternalProviderList,
    checks: Vec<KindCheck>,
    histories: Vec<Exchange<MetricHistoryRequest, MetricHistory>>,
    costs: Vec<Exchange<CostAllocationRequest, CostAllocation>>,
}

#[derive(Deserialize)]
struct KindCheck {
    kind: ExternalProviderKind,
    check: ExternalProviderCheck,
}

#[derive(Deserialize)]
struct Exchange<Q, A> {
    request: Q,
    answer: Answer<A>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Answer<T> {
    Value(T),
    Error(AppError),
}

impl<T> Answer<T> {
    fn result(self) -> Result<T, AppError> {
        match self {
            Self::Value(value) => Ok(value),
            Self::Error(error) => Err(error),
        }
    }
}

fn reply<T: Send + 'static>(answer: Result<T, AppError>) -> Read<T> {
    Box::pin(async move { answer })
}

fn refused(message: &str, kind: AppErrorKind) -> AppError {
    AppError::new(message, kind)
}

impl ExternalMetricsFixture {
    pub fn configure(&self, state: &str) {
        let answers = self.answers(state);
        *self.current.lock().unwrap() = Current {
            state: Some(state.to_owned()),
            providers: answers.list.providers.clone(),
            ..Default::default()
        };
    }

    pub fn queries(&self) -> u64 {
        self.current.lock().unwrap().queries
    }

    fn answers(&self, state: &str) -> &StateAnswers {
        self.states
            .iter()
            .find(|known| known.state == state)
            .unwrap_or_else(|| panic!("unknown external metrics state {state}"))
    }

    /// The first answer in the current state. A provider added without any registered answers as
    /// in `complete`, as in the mock.
    fn find<T>(
        &self,
        current: &Current,
        find: impl Fn(&StateAnswers) -> Option<T>,
    ) -> Result<T, AppError> {
        [current.state.as_deref().unwrap_or("none"), "complete"]
            .into_iter()
            .find_map(|state| find(self.answers(state)))
            .ok_or_else(|| {
                refused(
                    "The fixture has no such external metrics answer",
                    AppErrorKind::Validation,
                )
            })
    }

    fn registered(
        current: &Current,
        id: &str,
        context: &str,
    ) -> Result<ExternalProviderProfile, AppError> {
        current
            .providers
            .iter()
            .find(|provider| provider.id == id && provider.cluster_context == context)
            .cloned()
            .ok_or_else(|| {
                refused(
                    "This metrics provider is no longer registered.",
                    AppErrorKind::NotFound,
                )
            })
    }

    pub fn list(&self, context: &str) -> Read<ExternalProviderList> {
        let current = self.current.lock().unwrap();
        reply(Ok(ExternalProviderList {
            providers: current
                .providers
                .iter()
                .filter(|provider| provider.cluster_context == context)
                .cloned()
                .collect(),
            url_allowed: current.state.as_deref() != Some("server"),
        }))
    }

    pub fn save(&self, request: ExternalProviderSaveRequest) -> Read<ExternalProviderProfile> {
        let mut current = self.current.lock().unwrap();
        let direct = matches!(request.endpoint, ExternalProviderEndpoint::Url { .. });
        let signs_in = request.auth != ExternalProviderAuth::None;
        let secret = request.secret.is_some_and(|secret| !secret.is_empty());
        if direct && current.state.as_deref() == Some("server") {
            return reply(Err(refused(
                "Only the server operator can register a URL.",
                AppErrorKind::UnsupportedOperation,
            )));
        }
        if !direct && (signs_in || secret) {
            return reply(Err(refused(
                "A provider behind the Kubernetes Service proxy cannot have its own credential.",
                AppErrorKind::Validation,
            )));
        }
        if signs_in && !secret {
            return reply(Err(refused(
                "Enter the credential for this provider.",
                AppErrorKind::Validation,
            )));
        }
        current.saved += 1;
        let profile = ExternalProviderProfile {
            id: format!("mock-provider-{}", current.saved),
            name: request.name,
            kind: request.kind,
            cluster_context: request.cluster_context,
            endpoint: request.endpoint,
            auth: request.auth,
            credential_stored: secret,
            cluster_labels: request.cluster_labels,
            managed: false,
        };
        current.providers.push(profile.clone());
        reply(Ok(profile))
    }

    pub fn remove(&self, request: &ExternalProviderRequest) -> Read<()> {
        let mut current = self.current.lock().unwrap();
        let found = Self::registered(&current, &request.provider_id, &request.cluster_context);
        reply(found.and_then(|provider| {
            if provider.managed {
                return Err(refused(
                    "The server operator manages this provider.",
                    AppErrorKind::UnsupportedOperation,
                ));
            }
            current.providers.retain(|known| known.id != provider.id);
            Ok(())
        }))
    }

    pub fn check(&self, request: &ExternalProviderRequest) -> Read<ExternalProviderCheck> {
        let current = self.current.lock().unwrap();
        let found = Self::registered(&current, &request.provider_id, &request.cluster_context);
        reply(found.and_then(|provider| {
            self.find(&current, |answers| {
                answers
                    .checks
                    .iter()
                    .find(|known| known.kind == provider.kind)
                    .map(|known| known.check.clone())
            })
        }))
    }

    /// The export has a fixed window. Its times move to the window that was asked for.
    pub fn history(&self, request: &MetricHistoryRequest) -> Read<MetricHistory> {
        let mut current = self.current.lock().unwrap();
        current.queries += 1;
        let found = Self::registered(&current, &request.provider_id, &request.cluster_context);
        let length = request.window.end - request.window.start;
        reply(found.and_then(|provider| {
            let answer = self.find(&current, |answers| {
                answers
                    .histories
                    .iter()
                    .find(|known| {
                        known.request.target == request.target
                            && known.request.window.end - known.request.window.start == length
                            && known.request.window.step_seconds == request.window.step_seconds
                    })
                    .map(|known| known.answer.clone())
            })?;
            let mut history = answer.result()?;
            let moved = request.window.end - history.window.end;
            history.provider_id = provider.id;
            history.provider_name = provider.name;
            history.window = request.window;
            history
                .results
                .retain(|result| request.templates.contains(&result.template));
            for point in history
                .results
                .iter_mut()
                .flat_map(|result| &mut result.series)
                .flat_map(|series| &mut series.points)
            {
                point.time += moved;
            }
            Ok(history)
        }))
    }

    pub fn cost(&self, request: &CostAllocationRequest) -> Read<CostAllocation> {
        let mut current = self.current.lock().unwrap();
        current.queries += 1;
        let found = Self::registered(&current, &request.provider_id, &request.cluster_context);
        let length = request.end - request.start;
        reply(found.and_then(|provider| {
            let answer = self.find(&current, |answers| {
                answers
                    .costs
                    .iter()
                    .find(|known| {
                        known.request.grouping == request.grouping
                            && known.request.namespaces == request.namespaces
                            && known.request.workload == request.workload
                            && known.request.end - known.request.start == length
                    })
                    .map(|known| known.answer.clone())
            })?;
            let mut cost = answer.result()?;
            let moved = request.end - cost.end;
            cost.provider_id = provider.id;
            cost.provider_name = provider.name;
            cost.start += moved;
            cost.end += moved;
            for gap in &mut cost.gaps {
                gap.start += moved;
                gap.end += moved;
            }
            Ok(cost)
        }))
    }
}

macro_rules! fixture {
    () => {
        fn external_providers(
            &self,
            request: kubecove_lib::models::ExternalProviderListRequest,
        ) -> Read<kubecove_lib::models::ExternalProviderList> {
            self.areas.external_metrics.list(&request.cluster_context)
        }
        fn save_external_provider(
            &self,
            request: kubecove_lib::models::ExternalProviderSaveRequest,
        ) -> Read<kubecove_lib::models::ExternalProviderProfile> {
            self.areas.external_metrics.save(request)
        }
        fn remove_external_provider(
            &self,
            request: kubecove_lib::models::ExternalProviderRequest,
        ) -> Read<()> {
            self.areas.external_metrics.remove(&request)
        }
        fn check_external_provider(
            &self,
            request: kubecove_lib::models::ExternalProviderRequest,
        ) -> Read<kubecove_lib::models::ExternalProviderCheck> {
            self.areas.external_metrics.check(&request)
        }
        fn metric_history(
            &self,
            request: kubecove_lib::models::MetricHistoryRequest,
        ) -> Read<kubecove_lib::models::MetricHistory> {
            self.areas.external_metrics.history(&request)
        }
        fn cost_allocation(
            &self,
            request: kubecove_lib::models::CostAllocationRequest,
        ) -> Read<kubecove_lib::models::CostAllocation> {
            self.areas.external_metrics.cost(&request)
        }
    };
}
pub(crate) use fixture;
