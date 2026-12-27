// Draws line charts as SVG: one line, optional trade markers and reference lines, a crosshair with
// a readout for mouse, touch and keyboard, and the same numbers as a table.
'use strict';

const SVG = 'http://www.w3.org/2000/svg';
function draw(tag, attributes, ...content) {
  const node = document.createElementNS(SVG, tag);
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, value);
  node.append(...content);
  return node;
}

// Round steps such as 1, 2 or 5 times a power of ten.
function roundStep(span, count) {
  const raw = span / count;
  const power = 10 ** Math.floor(Math.log10(raw));
  return [1, 2, 5, 10].map((n) => n * power).find((step) => step >= raw);
}
function ticks(low, high, step) {
  const list = [];
  for (let n = Math.ceil(low / step); n * step <= high + step * 1e-9; n++) list.push(n * step);
  return list;
}

/**
 * lineChart(target, {
 *   label,                        what the chart shows, for screen readers
 *   points: [{ x, y, text }],     sorted by x; text is the exact value to show
 *   marks:  [{ x, y, up, text }], trades: a triangle pointing up or down
 *   lines:  [{ y, text }],        dashed reference lines
 *   second: [{ x, y }],           a quieter line to compare with
 *   endText,                      the label at the end of the line, if not its last value
 *   xTicks: [{ x, text }], xText: (x) => text, yText: (y) => text, dots: boolean, height
 * })
 * Calling it again on the same target redraws it and keeps the crosshair where it was.
 */
function lineChart(target, { label, points, marks = [], lines = [], second = [], endText, xTicks, xText, yText, dots = false, height = 250 }) {
  const state = (target.chartState ??= { focus: null });
  const width = Math.max(target.clientWidth, 260);
  // The latest value is written to the right of the line.
  const longest = (endText ?? points.at(-1)?.text ?? '').length;
  const edge = { top: 14, right: Math.max(68, longest * 7.5 + 14), bottom: 26, left: 58 };
  if (points.length < 2) {
    target.replaceChildren(Object.assign(document.createElement('div'), { className: 'empty', textContent: 'Waiting for prices.' }));
    return;
  }
  const first = points[0].x;
  const last = points.at(-1).x;
  const values = [...points, ...marks, ...lines, ...second].map((p) => p.y);
  let low = Math.min(...values);
  let high = Math.max(...values);
  const room = (high - low) * 0.08 || Math.abs(high) * 0.001 || 1;
  low -= room;
  high += room;
  const x = (value) => edge.left + ((value - first) / (last - first)) * (width - edge.left - edge.right);
  const y = (value) => edge.top + ((high - value) / (high - low)) * (height - edge.top - edge.bottom);

  const svg = draw('svg', { viewBox: `0 0 ${width} ${height}`, width, height, tabindex: 0, role: 'img', 'aria-label': `${label}. Now ${points.at(-1).text}. Use the arrow keys to read values.` });
  for (const value of ticks(low, high, roundStep(high - low, 5))) {
    svg.append(
      draw('line', { class: 'grid', x1: edge.left, x2: width - edge.right, y1: y(value), y2: y(value) }),
      draw('text', { x: edge.left - 8, y: y(value) + 4, 'text-anchor': 'end' }, yText(value)),
    );
  }
  // Labels that would run into the next one are left out. The last one is the most recent, so it stays.
  let free = Infinity;
  for (const tick of [...xTicks(first, last, width)].sort((a, b) => b.x - a.x)) {
    const half = tick.text.length * 3.6;
    if (x(tick.x) + half > free) continue;
    free = x(tick.x) - half - 8;
    svg.append(draw('text', { x: x(tick.x), y: height - 6, 'text-anchor': 'middle' }, tick.text));
  }
  // Reference lines that sit too close together share the first label; the table has them all.
  let labelled = -Infinity;
  for (const line of [...lines].sort((a, b) => b.y - a.y)) {
    svg.append(draw('line', { class: 'reference', x1: edge.left, x2: width - edge.right, y1: y(line.y), y2: y(line.y) }));
    if (y(line.y) - labelled < 15) continue;
    labelled = y(line.y);
    svg.append(draw('text', { class: 'halo', x: edge.left + 6, y: y(line.y) - 5 }, line.text));
  }
  const path = (list) => list.map((p) => `${x(p.x).toFixed(1)},${y(p.y).toFixed(1)}`).join(' ');
  if (second.length) svg.append(draw('polyline', { class: 'second', points: path(second) }));
  svg.append(draw('polyline', { class: 'series', points: path(points) }));
  if (dots) for (const p of points) svg.append(draw('circle', { class: 'dot', cx: x(p.x), cy: y(p.y), r: 4 }));
  for (const mark of marks) {
    const [cx, cy, d] = [x(mark.x), y(mark.y), mark.up ? 1 : -1];
    svg.append(draw('path', { class: mark.up ? 'mark up-mark' : 'mark down-mark', d: `M${cx},${cy} l6,${11 * d} h-12 z` }));
  }
  const end = points.at(-1);
  svg.append(
    draw('circle', { class: 'dot', cx: x(end.x), cy: y(end.y), r: 4 }),
    draw('text', { class: 'end', x: x(end.x) + 9, y: y(end.y) + 4 }, endText ?? end.text),
  );

  const crosshair = draw('g', { visibility: 'hidden' });
  const hair = draw('line', { class: 'hair', y1: edge.top, y2: height - edge.bottom });
  const focusDot = draw('circle', { class: 'dot', r: 5 });
  crosshair.append(hair, focusDot);
  svg.append(crosshair);
  const readout = document.createElement('div');
  readout.className = 'readout';
  readout.hidden = true;

  const show = (index) => {
    const p = points[index];
    state.focus = p.x;
    crosshair.setAttribute('visibility', 'visible');
    for (const name of ['x1', 'x2']) hair.setAttribute(name, x(p.x));
    focusDot.setAttribute('cx', x(p.x));
    focusDot.setAttribute('cy', y(p.y));
    const row = (tag, text) => Object.assign(document.createElement(tag), { textContent: text });
    const near = marks.filter((mark) => Math.abs(x(mark.x) - x(p.x)) <= 6);
    readout.replaceChildren(row('strong', p.text), row('span', xText(p.x)), ...near.map((mark) => row('span', mark.text)));
    readout.hidden = false;
    readout.style.left = `${Math.min(x(p.x) + 12, width - readout.offsetWidth - 4)}px`;
    if (x(p.x) + 12 + readout.offsetWidth > width) readout.style.left = `${x(p.x) - readout.offsetWidth - 12}px`;
  };
  const hide = () => {
    state.focus = null;
    crosshair.setAttribute('visibility', 'hidden');
    readout.hidden = true;
  };
  const closest = (value) => points.reduce((best, p, i) => (Math.abs(p.x - value) < Math.abs(points[best].x - value) ? i : best), 0);
  svg.onpointermove = (event) => {
    const at = (event.clientX - svg.getBoundingClientRect().left - edge.left) / (width - edge.left - edge.right);
    show(closest(first + Math.min(Math.max(at, 0), 1) * (last - first)));
  };
  svg.onpointerleave = hide;
  svg.onblur = () => { if (svg.isConnected) hide(); };
  svg.onkeydown = (event) => {
    const step = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
    if (event.key === 'Escape') return hide();
    if (!step) return;
    event.preventDefault();
    const jump = dots ? step : step * Math.max(1, Math.round(points.length / 60));
    const from = state.focus === null ? points.length - 1 : closest(state.focus) + jump;
    show(Math.min(Math.max(from, 0), points.length - 1));
  };

  const focused = target.contains(document.activeElement);
  target.classList.add('chart');
  target.replaceChildren(svg, readout);
  const kept = state.focus;
  if (focused) svg.focus({ preventScroll: true });
  if (kept !== null && kept >= first) show(closest(kept));
}

// Clock times at a round step, as many as fit.
function timeTicks(first, last, width) {
  const fit = Math.max(2, Math.floor((width - 126) / 95));
  const step = [5, 10, 15, 30, 60, 120, 300, 600].map((s) => s * 1000).find((s) => (last - first) / s <= fit) ?? 900_000;
  return ticks(first, last, step).map((x) => ({ x, text: clock(x, step < 60_000) }));
}
const clock = (at, seconds = true) =>
  new Date(at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', ...(seconds && { second: '2-digit' }) });
