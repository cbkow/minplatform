// pptx-svg: one SVG per slide, from a WebAssembly build
import { PptxRenderer } from 'pptx-svg';
let r;
window.S28 = {
  async open(buf) { r = new PptxRenderer(); await r.init(await (await fetch('/nm/pptx-svg/dist/main.wasm')).arrayBuffer()); await r.loadPptx(buf); return r.getSlideCount(); },
  async show(i, stage) { stage.innerHTML = r.renderSlideSvg(i); const s = stage.querySelector('svg'); if (s) { if (!s.getAttribute('viewBox')) s.setAttribute('viewBox', `0 0 ${parseFloat(s.getAttribute('width'))} ${parseFloat(s.getAttribute('height'))}`); s.setAttribute('width', stage.clientWidth); s.setAttribute('height', stage.clientHeight); } },
};
