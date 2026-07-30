/*
 * Rasteriza a marca para PNG sem dependências externas.
 *
 * As formas são simples o bastante para serem testadas analiticamente — setores
 * de anel e um segmento de reta com ponta arredondada — então cada pixel é
 * resolvido por supersampling 4x4 em vez de um motor de SVG.
 *
 *   node brand/render.cjs
 */

const fs = require("fs");
const path = require("path");
const zlib = require("zlib");

// ---------------------------------------------------------------- PNG

const CRC_TABLE = (() => {
  const t = new Int32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c;
  }
  return t;
})();

function crc32(buf) {
  let c = -1;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ -1) >>> 0;
}

function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body));
  return Buffer.concat([len, body, crc]);
}

function encodePng(size, rgba) {
  const raw = Buffer.alloc((size * 4 + 1) * size);
  for (let y = 0; y < size; y++) {
    raw[y * (size * 4 + 1)] = 0; // filtro "none"
    rgba.copy(raw, y * (size * 4 + 1) + 1, y * size * 4, (y + 1) * size * 4);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", zlib.deflateSync(raw, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

// ---------------------------------------------------------------- geometria

const hex = (h) => [
  parseInt(h.slice(1, 3), 16),
  parseInt(h.slice(3, 5), 16),
  parseInt(h.slice(5, 7), 16),
];

/* Ângulo horário a partir das 12h, no sistema do SVG (y para baixo). */
function angleAt(dx, dy) {
  const a = (Math.atan2(dx, -dy) * 180) / Math.PI;
  return a < 0 ? a + 360 : a;
}

function inArc(dx, dy, rInner, rOuter, from, to) {
  const r = Math.hypot(dx, dy);
  if (r < rInner || r > rOuter) return false;
  const span = to - from;
  let t = angleAt(dx, dy) - from;
  while (t < 0) t += 360;
  while (t >= 360) t -= 360;
  return t <= span;
}

/* Ponto a `rad` do centro, no ângulo horário `deg`. */
function polar(deg, rad) {
  const r = (deg * Math.PI) / 180;
  return [32 + rad * Math.sin(r), 32 - rad * Math.cos(r)];
}

function nearSegment(x, y, ax, ay, bx, by, halfWidth) {
  const vx = bx - ax;
  const vy = by - ay;
  const t = Math.max(0, Math.min(1, ((x - ax) * vx + (y - ay) * vy) / (vx * vx + vy * vy)));
  return Math.hypot(x - (ax + t * vx), y - (ay + t * vy)) <= halfWidth;
}

function roundedRect(px, py, size, radius) {
  const cx = Math.min(Math.max(px, radius), size - radius);
  const cy = Math.min(Math.max(py, radius), size - radius);
  return Math.hypot(px - cx, py - cy) <= radius;
}

// ---------------------------------------------------------------- desenho

const SS = 4; // amostras por eixo

/*
 * `layers` é pintada de trás para frente: a última que contém a amostra vence.
 * Resolver por amostra (em vez de compor camada a camada) elimina a costura
 * clara nas fronteiras entre segmentos adjacentes.
 */
function render(size, layers) {
  const buf = Buffer.alloc(size * size * 4);
  const step = 1 / SS;
  const offset = step / 2;

  for (let py = 0; py < size; py++) {
    for (let px = 0; px < size; px++) {
      let r = 0;
      let g = 0;
      let b = 0;
      let hits = 0;

      for (let sy = 0; sy < SS; sy++) {
        for (let sx = 0; sx < SS; sx++) {
          const x = px + offset + sx * step;
          const y = py + offset + sy * step;
          let color = null;
          for (const layer of layers) if (layer.hit(x, y, size)) color = layer.color;
          if (color) {
            r += color[0];
            g += color[1];
            b += color[2];
            hits++;
          }
        }
      }

      const i = (py * size + px) * 4;
      if (hits > 0) {
        buf[i] = Math.round(r / hits);
        buf[i + 1] = Math.round(g / hits);
        buf[i + 2] = Math.round(b / hits);
        buf[i + 3] = Math.round((hits / (SS * SS)) * 255);
      }
    }
  }

  return encodePng(size, buf);
}

/* Converte um teste no espaço da arte (64 unidades) para o espaço do pixel. */
function art(fn, { scale, nudgeY = 0 }) {
  return (x, y, size) => {
    const unit = (size * scale) / 64;
    return fn((x - size / 2) / unit + 32, (y - size / 2) / unit + 32 + nudgeY);
  };
}

// Segmentos do arco: [de, até, cor]. O decorrido vai de 205° a 415°, o restante
// fecha a volta. As proporções espelham uma quebra real de tokens.
const SEGMENTS = [
  [55, 205, "#c3c2b7"], // restante
  [205, 229.1, "#2a78d6"], // input
  [232.1, 248.2, "#eb6834"], // output
  [251.2, 295.4, "#1baf7a"], // cache creation
  [298.4, 415, "#eda100"], // cache read
];

function markLayers(opts) {
  const layers = SEGMENTS.map(([from, to, color]) => ({
    color: hex(color),
    hit: art((x, y) => inArc(x - 32, y - 32, 18, 26, from, to), opts),
  }));

  const [ax, ay] = polar(205, 16);
  const [bx, by] = polar(205, 28);
  layers.push({
    color: hex("#0b0b0b"),
    hit: art((x, y) => nearSegment(x, y, ax, ay, bx, by, 2), opts),
  });

  return layers;
}

function trayLayers(color, opts) {
  const ink = hex(color);
  const [ax, ay] = polar(205, 15.5);
  const [bx, by] = polar(205, 28.5);
  return [
    { color: ink, hit: art((x, y) => inArc(x - 32, y - 32, 17.5, 26.5, 205, 415), opts) },
    { color: ink, hit: art((x, y) => nearSegment(x, y, ax, ay, bx, by, 2.75), opts) },
  ];
}

// ---------------------------------------------------------------- saída

const out = path.join(__dirname);

// Ícone do app: a marca segmentada sobre a superfície de papel, para que o traço
// de origem (tinta) continue legível em qualquer tema da barra de tarefas.
const appIcon = [
  { color: hex("#f9f9f7"), hit: (x, y, size) => roundedRect(x, y, size, size * 0.176) },
  ...markLayers({ scale: 0.78125 }),
];
fs.writeFileSync(path.join(out, "icon-1024.png"), render(1024, appIcon));

// Bandeja: variante mono em Sinal — um azul de meio-tom lê tanto sobre a barra
// clara (#f3f3f3) quanto sobre a escura (#202020), e o Windows não tem ícone
// template como o macOS.
const tray = trayLayers("#3987e5", { scale: 1, nudgeY: 1.2 });
fs.writeFileSync(path.join(out, "tray-32.png"), render(32, tray));
fs.writeFileSync(path.join(out, "tray-64.png"), render(64, tray));

console.log("gerado: icon-1024.png, tray-32.png, tray-64.png");
