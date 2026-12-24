//! Recovery reads through a remote server.

macro_rules! remote {
    () => {
        route!(
            recovery_snapshot(
                context: String,
                target: kubecove_lib::models::RecoveryTarget,
                workload: Option<kubecove_lib::models::DeliveryObjectRef>,
            ) -> kubecove_lib::models::RecoverySnapshot,
            "get_recovery_snapshot",
            json!({"clusterContext":context,"target":target,"workload":workload})
        );
        route!(
            recovery_report(
                context: String,
                request: kubecove_lib::models::RecoveryRequest,
            ) -> kubecove_lib::models::RecoveryReport,
            "get_recovery_report",
            json!({"clusterContext":context,"request":request})
        );
    };
}
pub(super) use remote;
