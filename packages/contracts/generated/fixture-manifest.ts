/* Generated from packages/contracts/schemas by scripts/generate.mjs. Do not edit. */

/**
 * Hash manifest for checked-in fixtures and the signed manifest for large fixture payloads.
 */
export interface FixtureManifest {
  schemaVersion: number;
  generatedBy: string;
  signature?: Signature;
  fixtures: FixtureEntry[];
}
export interface Signature {
  algorithm: "ed25519";
  publicKey: string;
  value: string;
}
export interface FixtureEntry {
  path: string;
  bytes: number;
  sha256: string;
  kind: string;
  source?: string;
  sourceUrl?: string;
  retrieved?: string;
  redistribution: string;
  attribution: Attribution;
  originalMetadata?: {};
  expected?: {};
}
export interface Attribution {
  text: string;
  /**
   * SPDX identifier or licence name
   */
  licence: string;
  url?: string;
}
