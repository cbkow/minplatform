// @jvmr/pptx-to-html: absolutely positioned HTML per slide
import { pptxToHtml } from '@jvmr/pptx-to-html';
let s;
window.S28 = {
  async open(buf) { s = await pptxToHtml(buf, { width: 1920, height: 1080, scaleToFit: true, letterbox: false }); return s.length; },
  async show(i, stage) { stage.innerHTML = s[i]; },
};
