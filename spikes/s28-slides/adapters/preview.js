// pptx-preview: HTML per slide
import { init } from 'pptx-preview';
let p;
window.S28 = {
  async open(buf) { const stage = document.getElementById('stage'); p = init(stage, { width: 1920, height: 1080, mode: 'slide' }); await p.preview(buf); return p.slideCount; },
  async show(i, stage) { if (i !== p.currentIndex) { p.removeCurrentSlide(); p.currentIndex = i; p.renderSingleSlide(i); if (p.updatePagination) try { p.updatePagination(); } catch (e) {} } },
};
