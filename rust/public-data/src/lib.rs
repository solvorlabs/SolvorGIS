//! Public data source adapters and the offline download planner.
//!
//! The adapters record the delivery behaviour each source was measured to support
//! (range requests, CORS) so the planner can choose direct reads, a scoped proxy or
//! a pipeline-published derivative. Measurements: .build/evidence/proofs/source-probes.json.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryPath {
    /// Browser/webview reads byte ranges directly from the provider.
    DirectRange,
    /// Provider supports ranges but not browser CORS: read in the native engine or proxy.
    NativeRangeOnly,
    /// No usable ranges: ingest in the pipeline and publish a compliant derivative.
    PipelineDerivative,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceBehaviour {
    pub provider: String,
    pub supports_range: bool,
    pub cors_allows_any_origin: bool,
}

impl SourceBehaviour {
    pub fn delivery_path(&self) -> DeliveryPath {
        match (self.supports_range, self.cors_allows_any_origin) {
            (true, true) => DeliveryPath::DirectRange,
            (true, false) => DeliveryPath::NativeRangeOnly,
            (false, _) => DeliveryPath::PipelineDerivative,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_path_follows_measured_behaviour() {
        let s = |r, c| SourceBehaviour { provider: "x".into(), supports_range: r, cors_allows_any_origin: c };
        assert_eq!(s(true, true).delivery_path(), DeliveryPath::DirectRange);
        assert_eq!(s(true, false).delivery_path(), DeliveryPath::NativeRangeOnly);
        assert_eq!(s(false, true).delivery_path(), DeliveryPath::PipelineDerivative);
    }
}
