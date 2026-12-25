//! ADP-A shadow 实现占位（契约 V4.0 §2.5.2；Wave 2B 纯逻辑 / Wave 3 接线在此独占落地）。
//!
//! PR-A 仅冻结模块名 `tiered_basin::adaptive` 与 feature 门 `adaptive-policy`
//! （`#[cfg(feature = "adaptive-policy")] pub(crate) mod adaptive;`）与本占位文件。
//! 本占位零符号导出、零行为；Wave 2B 在本文件独占落地 `TieredBasinAdaptivePolicy`
//! 校验、`WorkerTimeLedger`、判定表与 `DecisionRing`（Owned 边界见 §7.1）。
