// pptxviewjs: a canvas (so a GIF can only be a still)
import { PPTXViewer } from 'pptxviewjs';
let v, c;
window.S28 = {
  async open(buf) { c = document.createElement('canvas'); c.width = 1920; c.height = 1080; c.style.cssText = 'width:1920px;height:1080px'; document.getElementById('stage').appendChild(c); v = new PPTXViewer({ canvas: c }); await v.loadFile(buf); return v.getSlideCount(); },
  async show(i) { await v.renderSlide(i, c); },
};
