//! `experiment-policy` 专属实验执行基座（首轮冻结 GCST）。
//! 默认路径 `Executor`/`core` 与本模块完全隔离。

#[allow(dead_code)] mod builder;
#[allow(dead_code)] pub(crate) mod controller_c;
#[allow(dead_code)] pub(crate) mod cursor;
#[allow(dead_code)] pub(crate) mod exp_ledger;
#[allow(dead_code)] pub(crate) mod ext_cap;
#[allow(dead_code)] pub(crate) mod executor;
#[allow(dead_code)] pub(crate) mod gcst;
#[allow(dead_code)] pub(crate) mod lease_gate;
#[allow(dead_code)] pub(crate) mod lock_audit;
#[allow(dead_code)] pub(crate) mod metrics;
#[allow(dead_code)] pub(crate) mod park_hub;
#[allow(dead_code)] pub(crate) mod prng;
#[allow(dead_code)] pub(crate) mod svc_pool;
#[allow(dead_code)] pub(crate) mod topology_g;
#[allow(dead_code)] pub(crate) mod topology_h;
#[allow(dead_code)] pub(crate) mod topology_o;
#[allow(dead_code)] pub(crate) mod topology_s;
#[allow(dead_code)] pub(crate) mod types;

#[cfg(test)]
mod c_integration_tests;
#[cfg(test)]
mod integration_tests;

pub use builder::{ExperimentBuildError, ExperimentBuilder, ExperimentPolicyConfig, TopologyKind};
pub use executor::{ExperimentExecutor, ExperimentJoinReport};
pub use lease_gate::GateStats;
pub use metrics::ExperimentMetrics;
pub use svc_pool::{DLedgerAuditReport, SvcPool, SvcPoolConfig, SvcPoolMetrics};
pub use types::{ExperimentMemoryReport, ExperimentTaskHandle};

#[cfg(test)]
pub(crate) fn serial_test_guard() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL_GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL_GUARD.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
