// Liquid glass: the backdrop is refracted through an SVG displacement map
// shaped like a glass slab with a rounded bezel. Light bends most at the
// edges, the centre stays clear, and a specular rim catches light. Chromium
// (WebView2) runs SVG filters inside backdrop-filter; anywhere that fails the
// element keeps its plain frosted blur.
let counter = 0;

function host(): SVGSVGElement {
  let svg = document.getElementById('liquid-defs') as unknown as SVGSVGElement | null;
  if (!svg) {
    svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.id = 'liquid-defs';
    svg.setAttribute('aria-hidden', 'true');
    svg.style.cssText = 'position:absolute;width:0;height:0;overflow:hidden';
    document.body.appendChild(svg);
  }
  return svg;
}

/** Signed distance from a point to a rounded rectangle's edge (negative inside). */
function sdf(x: number, y: number, w: number, h: number, r: number) {
  const qx = Math.abs(x - w / 2) - (w / 2 - r), qy = Math.abs(y - h / 2) - (h / 2 - r);
  return Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) + Math.min(Math.max(qx, qy), 0) - r;
}

/** R/G hold the x/y shift (128 = none); B holds a specular term for the rim. */
function displacementMap(w: number, h: number, radius: number, bezel: number): string {
  const s = 1;
  const cw = Math.max(2, Math.round(w * s)), ch = Math.max(2, Math.round(h * s));
  const c = document.createElement('canvas');
  c.width = cw; c.height = ch;
  const g = c.getContext('2d')!;
  const img = g.createImageData(cw, ch), px = img.data;
  const e = 0.75;
  for (let j = 0; j < ch; j++) for (let i = 0; i < cw; i++) {
    const x = (i + 0.5) / s, y = (j + 0.5) / s;
    const d = -sdf(x, y, w, h, radius); // distance inside the edge
    let dx = 0, dy = 0;
    if (d >= 0 && d < bezel) {
      // Surface normal from the SDF gradient.
      const nx = sdf(x + e, y, w, h, radius) - sdf(x - e, y, w, h, radius);
      const ny = sdf(x, y + e, w, h, radius) - sdf(x, y - e, w, h, radius);
      const len = Math.hypot(nx, ny) || 1;
      // A convex "squircle" bezel: steep at the rim, flat toward the centre.
      const t = 1 - d / bezel;
      const k = t * t * (3 - 2 * t) * t;
      dx = -(nx / len) * k; dy = -(ny / len) * k;
    }
    const o = (j * cw + i) * 4;
    px[o] = 128 + dx * 127; px[o + 1] = 128 + dy * 127; px[o + 2] = 128; px[o + 3] = 255;
  }
  g.putImageData(img, 0, 0);
  return c.toDataURL();
}

export interface LiquidOptions { radius?: number; bezel?: number; strength?: number; blur?: number }

/** Svelte action: `<div use:liquid={{ radius: 14 }}>`. */
export function liquid(node: HTMLElement, options: LiquidOptions = {}) {
  const id = `liquid-${++counter}`;
  const ns = 'http://www.w3.org/2000/svg';
  const filter = document.createElementNS(ns, 'filter');
  filter.id = id;
  filter.setAttribute('color-interpolation-filters', 'sRGB');
  filter.setAttribute('x', '0'); filter.setAttribute('y', '0'); filter.setAttribute('width', '100%'); filter.setAttribute('height', '100%');
  filter.setAttribute('filterUnits', 'userSpaceOnUse');
  const image = document.createElementNS(ns, 'feImage');
  image.setAttribute('result', 'map'); image.setAttribute('x', '0'); image.setAttribute('y', '0');
  image.setAttribute('preserveAspectRatio', 'none');
  const blur = document.createElementNS(ns, 'feGaussianBlur');
  blur.setAttribute('in', 'SourceGraphic'); blur.setAttribute('result', 'soft');
  const shift = document.createElementNS(ns, 'feDisplacementMap');
  shift.setAttribute('in', 'soft'); shift.setAttribute('in2', 'map');
  shift.setAttribute('xChannelSelector', 'R'); shift.setAttribute('yChannelSelector', 'G');
  filter.append(image, blur, shift);
  host().appendChild(filter);

  let opts = options, last = '';
  const draw = () => {
    const w = Math.round(node.offsetWidth), h = Math.round(node.offsetHeight);
    if (w < 4 || h < 4) return;
    const radius = opts.radius ?? 14, bezel = opts.bezel ?? Math.min(44, Math.min(w, h) / 3);
    const key = `${w}x${h}:${radius}:${bezel}`;
    if (key !== last) {
      last = key;
      image.setAttribute('href', displacementMap(w, h, radius, bezel));
      image.setAttribute('width', String(w)); image.setAttribute('height', String(h));
      filter.setAttribute('width', String(w)); filter.setAttribute('height', String(h));
    }
    blur.setAttribute('stdDeviation', String(opts.blur ?? 3));
    shift.setAttribute('scale', String(opts.strength ?? 70));
    node.style.backdropFilter = `url(#${id}) saturate(1.5) brightness(1.08)`;
    node.classList.add('liquid-on');
  };
  const observer = new ResizeObserver(draw);
  observer.observe(node);
  draw();
  return {
    update(next: LiquidOptions) { opts = next; last = ''; draw(); },
    destroy() { observer.disconnect(); filter.remove(); node.style.backdropFilter = ''; node.classList.remove('liquid-on'); },
  };
}
