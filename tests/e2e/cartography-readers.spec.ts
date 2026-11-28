/**
 * Cartography gate: open the exported SVG and PDF files in readers independent of the writer
 * (Cairo). PDFs are parsed and rendered by PDF.js, SVGs by the browser's own SVG engine (Skia).
 * Reads the file list from SOLVOR_CARTOGRAPHY_OUT and adds a `readers` entry per target.
 */
import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";
import { ROOT, record } from "./cartography-shared";

const PDFJS = path.join(ROOT, "node_modules", "pdfjs-dist", "build");
const ORIGIN = "http://readers.solvor.test";

test("exported SVG and PDF open in independent readers", async ({ page }) => {
  test.setTimeout(300_000);
  const facts = JSON.parse(readFileSync(process.env.SOLVOR_CARTOGRAPHY_OUT ?? "", "utf8")) as Record<string, { print?: { files?: Record<string, string>; layout?: { elements?: Array<{ type: string; text?: string }> } } }>;
  const files: Record<string, string> = {};
  await page.route(`${ORIGIN}/**`, async (route) => {
    const u = new URL(route.request().url());
    if (u.pathname === "/") return route.fulfill({ contentType: "text/html", body: "<!doctype html><title>readers</title><body></body>" });
    if (u.pathname.startsWith("/pdfjs/")) return route.fulfill({ contentType: "text/javascript", body: readFileSync(path.join(PDFJS, u.pathname.slice(7))) });
    const f = files[u.pathname.slice(1)];
    if (!f) return route.fulfill({ status: 404, body: "" });
    return route.fulfill({ contentType: f.endsWith(".pdf") ? "application/pdf" : "image/svg+xml", body: readFileSync(f) });
  });
  await page.goto(`${ORIGIN}/`);
  for (const [target, f] of Object.entries(facts)) {
    const pdf = f.print?.files?.pdf;
    const svg = f.print?.files?.svg;
    if (!pdf || !svg) continue;
    files[`${target}.pdf`] = pdf;
    files[`${target}.svg`] = svg;
    const title = f.print?.layout?.elements?.find((e) => e.type === "title")?.text ?? "";
    const pdfInfo = await page.evaluate(
      async ({ url, worker, title }) => {
        const lib = await import(`${location.origin}/pdfjs/pdf.mjs`);
        lib.GlobalWorkerOptions.workerSrc = worker;
        const doc = await lib.getDocument({ url, isEvalSupported: false }).promise;
        const p = await doc.getPage(1);
        const vp1 = p.getViewport({ scale: 1 });
        const vp = p.getViewport({ scale: 0.5 });
        const canvas = document.createElement("canvas");
        canvas.width = Math.ceil(vp.width);
        canvas.height = Math.ceil(vp.height);
        const ctx = canvas.getContext("2d") as CanvasRenderingContext2D;
        await p.render({ canvasContext: ctx, viewport: vp, canvas }).promise;
        const px = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
        let ink = 0;
        for (let i = 0; i < px.length; i += 4) if ((px[i] ?? 255) < 235 || (px[i + 1] ?? 255) < 235 || (px[i + 2] ?? 255) < 235) ink++;
        const text = (await p.getTextContent()).items.map((t: { str?: string }) => t.str ?? "").join(" ");
        const ops = await p.getOperatorList();
        const meta = await doc.getMetadata();
        return {
          reader: `PDF.js ${lib.version}`,
          pages: doc.numPages,
          widthPt: vp1.width,
          heightPt: vp1.height,
          inkRatio: ink / (px.length / 4),
          textSample: text.slice(0, 400),
          hasTitle: title !== "" && text.includes(title),
          hasOsm: text.includes("OpenStreetMap"),
          vectorOps: ops.fnArray.filter((op: number) => op === lib.OPS.constructPath || op === lib.OPS.fill || op === lib.OPS.stroke || op === lib.OPS.eoFill).length,
          imageOps: ops.fnArray.filter((op: number) => op === lib.OPS.paintImageXObject).length,
          subject: (meta.info as { Subject?: string }).Subject ?? null,
        };
      },
      { url: `${ORIGIN}/${target}.pdf`, worker: `${ORIGIN}/pdfjs/pdf.worker.mjs`, title },
    );
    const svgInfo = await page.evaluate(async (url) => {
      const img = new Image();
      img.src = url;
      await img.decode();
      const w = Math.min(1600, img.naturalWidth);
      const h = Math.round((img.naturalHeight / img.naturalWidth) * w);
      const canvas = document.createElement("canvas");
      canvas.width = w;
      canvas.height = h;
      const ctx = canvas.getContext("2d") as CanvasRenderingContext2D;
      ctx.fillStyle = "#fff";
      ctx.fillRect(0, 0, w, h);
      ctx.drawImage(img, 0, 0, w, h);
      const px = ctx.getImageData(0, 0, w, h).data;
      let ink = 0;
      for (let i = 0; i < px.length; i += 4) if ((px[i] ?? 255) < 235 || (px[i + 1] ?? 255) < 235 || (px[i + 2] ?? 255) < 235) ink++;
      const text = await (await fetch(url)).text();
      const parsed = new DOMParser().parseFromString(text, "image/svg+xml");
      return {
        reader: `${navigator.userAgent.match(/Edg\/[\d.]+/)?.[0] ?? "browser"} SVG`,
        parseError: parsed.getElementsByTagName("parsererror").length > 0,
        naturalWidthCssPx: img.naturalWidth,
        naturalHeightCssPx: img.naturalHeight,
        widthAttr: parsed.documentElement.getAttribute("width"),
        heightAttr: parsed.documentElement.getAttribute("height"),
        paths: parsed.getElementsByTagName("path").length,
        images: parsed.getElementsByTagName("image").length,
        inkRatio: ink / (px.length / 4),
      };
    }, `${ORIGIN}/${target}.svg`);
    expect(pdfInfo.pages).toBe(1);
    expect(pdfInfo.inkRatio).toBeGreaterThan(0.2);
    expect(pdfInfo.vectorOps).toBeGreaterThan(100);
    expect(pdfInfo.hasTitle).toBe(true);
    expect(pdfInfo.hasOsm).toBe(true);
    expect(svgInfo.parseError).toBe(false);
    expect(svgInfo.inkRatio).toBeGreaterThan(0.2);
    record(target, { readers: { pdf: pdfInfo, svg: svgInfo } });
  }
});
