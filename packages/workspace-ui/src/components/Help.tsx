/** In-app help: where each action lives in the shipped navigation, and the keyboard shortcuts. */
import { type Workspace, useWs } from "../store";
import { startTour } from "./Tour";
import { openDialog } from "./Dialogs";
import { GuideList } from "./Guides";

const TOPICS: Array<{ title: string; body: string }> = [
  { title: "Find and add data", body: "Browse Data (Alt+1) lists the public layers of the installed data set. Add Data (Alt+6) imports your own files, web services and STAC imagery." },
  { title: "Layers and styles", body: "Layers (Alt+2) shows the layer tree. Click a layer name for its settings: colours, a categorized, graduated, choropleth, heatmap or rule-based style, labels with their zoom range, and the legend those classes produce." },
  { title: "Inspect, select and measure", body: "Click a feature to identify it. The map tools on the left select by box, polygon, freehand or distance and measure distance, area, bearing and elevation. Escape leaves a tool." },
  { title: "Compare two maps", body: "The split-view button (◫) in the map tools opens Compare: pick the right pane's basemap and layers, link the panes so they share centre, scale and bearing, or unlink them. The active pane has a coloured outline; on narrow screens the panes stack." },
  { title: "Charts and dashboard", body: "The dashboard button (▥) opens charts of a layer's attributes. Clicking a bar filters the map to those features; the chip at the top of the map shows the filter and resets it. Every chart has a data table." },
  { title: "Print and export", body: "Share (Alt+5) → Open print layout, or the print button (⎙). Choose A4, A3 or a custom page, the scale and the elements; the preview is rendered from the same scene as the files. Export PDF or SVG (vector), PNG or JPEG at a DPI, or a georeferenced GeoTIFF of the map frame." },
  { title: "Styles, legend and attribution", body: "Share (Alt+5) shows the legend and sources of the visible layers and downloads the style (JSON) and the legend (SVG). Published maps show the same legend and attribution." },
  { title: "Analysis, imagery, terrain and routes", body: "Analyze (Alt+4) runs tools and chains; Imagery (Alt+8) handles rasters, time and weather; Terrain (Alt+9) elevation profiles and 3D; Directions (Alt+0) routes and stops; the command search (Ctrl+K) finds places, coordinates and actions." },
  { title: "Light or dark", body: "Settings (the gear in the top bar, or Ctrl+,) switches between Light, Dark and Same as system. The choice is kept on this device. Command search: “Theme”." },
  { title: "Work offline", body: "Offline (Alt+7) packages a project with its data for use without a network. On the desktop, print and export work offline with the installed data set." },
];

export function HelpPanel({ ws }: { ws: Workspace }) {
  const offline = useWs(ws, (s) => s.transport.offline);
  return (
    <section className="panel help-panel" aria-label="Help">
      <header className="panel-head">
        <h2>Help</h2>
        <button data-tip="Close" type="button" className="icon-btn panel-close" aria-label="Close help" onClick={() => ws.getState().openPanel(null)}>
          ×
        </button>
      </header>
      <button
        type="button"
        className="btn primary"
        data-tip="A one-minute walk through the workspace"
        data-testid="start-tour"
        onClick={() => {
          ws.getState().openPanel(null);
          startTour();
        }}
      >
        Take the product tour
      </button>
      <div className="help-links">
        <button type="button" className="btn" data-tip="Theme, units and start-up" onClick={() => openDialog("settings")}>
          Settings
        </button>
        <button type="button" className="btn" data-tip="Describe a problem and save the details" data-testid="open-report" onClick={() => openDialog("report")}>
          Report a problem
        </button>
        <button type="button" className="btn" data-tip="Version, data sources and licences" onClick={() => openDialog("about")}>
          About
        </button>
      </div>
      {offline && <p className="muted">You are offline: everything below except publishing and live services works with the installed data.</p>}
      {TOPICS.map((t) => (
        <details key={t.title}>
          <summary>{t.title}</summary>
          <p>{t.body}</p>
        </details>
      ))}
      <h3>Bring your own data</h3>
      <p className="muted">Short how-tos for basemaps, files, links, services, imagery, weather, elevation and offline use.</p>
      <GuideList />
      <h3>Keyboard</h3>
      <dl className="kv">
        <div>
          <dt>Ctrl+K</dt>
          <dd>Search places, coordinates and actions</dd>
        </div>
        <div>
          <dt>Alt+1 … Alt+0</dt>
          <dd>Open the panels in the top bar</dd>
        </div>
        <div>
          <dt>Arrows, + and −</dt>
          <dd>Pan and zoom the focused map</dd>
        </div>
        <div>
          <dt>Space / Enter / Backspace</dt>
          <dd>Add a point at the centre, finish, undo (drawing tools)</dd>
        </div>
        <div>
          <dt>Ctrl+Z / Ctrl+Y</dt>
          <dd>Undo and redo project changes (feature edits while editing)</dd>
        </div>
        <div>
          <dt>Right-click</dt>
          <dd>Actions for the map, a layer, a table row or a feature</dd>
        </div>
        <div>
          <dt>F2 / Delete</dt>
          <dd>Rename or remove the focused layer</dd>
        </div>
        <div>
          <dt>Ctrl+C</dt>
          <dd>Copy the selected attribute table rows</dd>
        </div>
        <div>
          <dt>Ctrl+,</dt>
          <dd>Settings</dd>
        </div>
        <div>
          <dt>F11</dt>
          <dd>Leave or enter fullscreen (desktop app)</dd>
        </div>
        <div>
          <dt>Escape</dt>
          <dd>Close the innermost tool, popup or panel</dd>
        </div>
      </dl>
    </section>
  );
}
