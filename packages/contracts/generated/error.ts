/* Generated from packages/contracts/schemas by scripts/generate.mjs. Do not edit. */

/**
 * Typed error returned by engine, worker and API operations.
 */
export interface SolvorError {
  code:
    | "invalid_input"
    | "unsupported_format"
    | "invalid_crs"
    | "missing_crs_grid"
    | "invalid_geometry"
    | "offline_coverage"
    | "disk_space"
    | "cancelled"
    | "upstream_unavailable"
    | "not_found"
    | "permission_denied"
    | "internal";
  message: string;
  /**
   * User-facing recovery action
   */
  action?: string;
  /**
   * Missing CRS grid name, for missing_crs_grid
   */
  grid?: string;
}
