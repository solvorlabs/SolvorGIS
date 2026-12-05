import { ContextMenuHost } from "./components/ContextMenu";
import { DialogHost } from "./components/Dialogs";
import { Notices } from "./components/Notices";
import type { Workspace } from "./store";

/** Notices, right-click menus and dialogs: drawn once, above everything. */
export function AppOverlays({ ws }: { ws?: Workspace | null }) {
  return (
    <>
      <Notices />
      <ContextMenuHost />
      <DialogHost ws={ws} />
    </>
  );
}
