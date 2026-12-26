//! Access explanation, the capacity chain and grouped topology.
use super::super::*;
use kubecove_lib::models::{
    AccessExplanation, AccessExplanationRequest, CapacityChain, CapacityChainRequest,
};

/// `exportAccessCapacity` in `e2e/parity/visual/export-access-capacity.ts`.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct AccessCapacityFixture {
    states: Vec<Scripted>,
    #[serde(skip)]
    state: Mutex<Option<String>>,
}

#[derive(Deserialize)]
struct Scripted {
    state: String,
    access: AccessExplanation,
    chains: Vec<CapacityChain>,
}

// The visual and frame harnesses share the fixture but run no scenarios.
#[allow(dead_code)]
impl AccessCapacityFixture {
    /// `configureAccessCapacity` of the web mock.
    pub fn configure(&self, state: &str) {
        assert!(
            self.states.iter().any(|scripted| scripted.state == state),
            "unknown access and capacity state {state}"
        );
        *self.state.lock().unwrap() = Some(state.to_owned());
    }

    fn scripted(&self) -> Option<&Scripted> {
        let state = self.state.lock().unwrap();
        let state = state.as_deref().unwrap_or("base");
        self.states.iter().find(|scripted| scripted.state == state)
    }

    /// The exported answer names the operation that was asked for.
    pub fn access(&self, request: AccessExplanationRequest) -> Result<AccessExplanation, AppError> {
        let scripted = self
            .scripted()
            .ok_or_else(|| missing("access explanation"))?;
        Ok(AccessExplanation {
            cluster: request.cluster_context,
            target: request.target,
            ..scripted.access.clone()
        })
    }

    pub fn chain(&self, request: &CapacityChainRequest) -> Result<CapacityChain, AppError> {
        self.scripted()
            .and_then(|scripted| {
                scripted.chains.iter().find(|chain| {
                    chain.object.kind == request.kind && chain.object.name == request.name
                })
            })
            .cloned()
            .ok_or_else(|| missing(&format!("capacity chain of {}", request.name)))
    }
}

fn missing(what: &str) -> AppError {
    AppError::new(format!("No exported {what}"), AppErrorKind::NotFound)
}

macro_rules! fixture {
    () => {
        fn access_explanation(
            &self,
            request: kubecove_lib::models::AccessExplanationRequest,
        ) -> Read<kubecove_lib::models::AccessExplanation> {
            let context = request.cluster_context.clone();
            let answer = self.areas.access_capacity.access(request);
            let read = self.timing.read("get_access_explanation", &context, "", ());
            Box::pin(async move {
                read.await?;
                answer
            })
        }
        fn capacity_chain(
            &self,
            request: kubecove_lib::models::CapacityChainRequest,
        ) -> Read<kubecove_lib::models::CapacityChain> {
            let answer = self.areas.access_capacity.chain(&request);
            let read = self.timing.read(
                "get_capacity_chain",
                &request.cluster_context,
                &request.namespace,
                (),
            );
            Box::pin(async move {
                read.await?;
                answer
            })
        }
    };
}
pub(crate) use fixture;
