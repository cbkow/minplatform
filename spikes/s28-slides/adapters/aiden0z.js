// @aiden0z/pptx-renderer: HTML/SVG DOM in the browser
import { PptxViewer, RECOMMENDED_ZIP_LIMITS } from '@aiden0z/pptx-renderer';
let v, h;
window.S28 = {
  async open(buf) {
    const side = document.createElement('div'); side.style.cssText = 'position:absolute;left:-9999px;top:0;width:960px;height:540px;overflow:hidden';
    document.body.appendChild(side);
    const big = {}; for (const k of Object.keys(RECOMMENDED_ZIP_LIMITS || {})) big[k] = Number.MAX_SAFE_INTEGER;   // a deck of half a gigabyte is over the recommended limits
    const noemb = window.S28_NOEMB ? { embeddedFontLimits: { maxFaces: 0 } } : {};   // leave the file's own fonts unread
    v = await PptxViewer.open(buf, side, { ...noemb, zipLimits: big, lazySlides: true, lazyMedia: true, listOptions: { windowed: true, initialSlides: 1, batchSize: 1 } });
    return v.slideCount;
  },
  async show(i, stage) { if (h && h.dispose) h.dispose(); stage.innerHTML = ''; h = v.renderSlideToContainer(i, stage, stage.clientWidth / 960); if (h && h.ready) await h.ready; },
};
