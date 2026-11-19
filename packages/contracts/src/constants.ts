/** Runtime constants shared by clients. Import from "@solvor/contracts/constants" in UI code:
 *  the package root also builds Ajv validators, which compile with `new Function` and are not
 *  allowed under the desktop's Content Security Policy. */

/** Current project document schema version. Older documents are migrated by the store. */
export const PROJECT_SCHEMA_VERSION = 2;
/** Highest public map viewer contract this build can render. */
export const VIEWER_VERSION = 1;
