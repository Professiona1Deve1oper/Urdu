// Pieces that the trading screen and the monthly report share.
'use strict';

const $ = (id) => document.getElementById(id);

async function api(method, path, body) {
  const response = await fetch('/api' + path, {
    method,
    headers: { 'content-type': 'application/json' },
    body: body && JSON.stringify(body),
  });
  const answer = await response.json();
  if (!response.ok) throw new Error(answer.error);
  return answer;
}

// Text always goes in through textContent, so names can never become markup.
function el(tag, className, ...content) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  node.append(...content);
  return node;
}
function button(text, className, action) {
  const node = el('button', className, text);
  node.type = 'button';
  node.onclick = action;
  return node;
}
// Amounts arrive as exact text. This only adds separators and never does arithmetic.
const amount = (text) => text.replace(/\B(?=(\d{3})+(?=\.))/g, ',');
const shares = (count) => count.toLocaleString('en-US');
const trend = (text) => (/^-/.test(text) ? 'down' : /[1-9]/.test(text) ? 'up' : '');
const signed = (text) => (trend(text) === 'up' ? '+' : '') + amount(text);

// Updates what is on screen to match a new version, without disturbing focus or scrolling.
function morph(old, next) {
  if (old.nodeName !== next.nodeName) return old.replaceWith(next);
  if (old.nodeType === Node.TEXT_NODE) {
    if (old.data !== next.data) old.data = next.data;
    return;
  }
  for (const { name } of [...old.attributes]) if (!next.hasAttribute(name)) old.removeAttribute(name);
  for (const { name, value } of next.attributes) if (old.getAttribute(name) !== value) old.setAttribute(name, value);
  old.onclick = next.onclick;
  const [before, after] = [[...old.childNodes], [...next.childNodes]];
  after.forEach((child, i) => (before[i] ? morph(before[i], child) : old.append(child)));
  before.slice(after.length).forEach((child) => child.remove());
}
function show(target, node) {
  const box = $(target);
  if (box.children.length === 1) morph(box.firstElementChild, node);
  else box.replaceChildren(node);
}

function table(target, headings, rows, empty) {
  if (!rows.length) return show(target, el('div', 'empty', empty));
  const head = el('tr', '', ...headings.map((h) => el('th', h[0] === '#' ? 'n' : '', h.replace('#', ''))));
  show(target, el('table', '', el('thead', '', head), el('tbody', '', ...rows)));
}

const day = (text) => new Date(text + 'T12:00').toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short', year: 'numeric' });
const cell = (content, className = '') => el('td', className, content);
const percentText = (number) => (number > 0 ? '+' : '') + number.toFixed(2) + '%';
const total = (label, text, className = '') => el('div', '', el('dt', '', label), el('dd', className, text));
const CAUSES = {
  stock: (p) => [`${p.symbol} moved`, 'The stock, and options and futures that depend on it'],
  report: (p) => [`${p.symbol} reported`, 'With the results out, its options lose what they cost extra. The jump itself is counted as the stock moving'],
  volatility: (p) => [`${p.symbol} volatility`, 'People expect it to move more or less than before, which changes what options cost'],
  currency: (p) => [`${p.symbol} moved`, 'The exchange rate'],
  oil: () => ['Oil moved', 'Futures on oil'],
  rates: () => ['Interest rates moved', 'Bonds and swaps, and a little of every option and future'],
  time: () => ['Time passed', 'Options lose value every day, and bonds move towards their final price'],
  trades: () => ['Trades and price gaps', 'What trades of that day gained or lost since, and the gap between bid and ask'],
  prices: () => ['Prices moved', 'Closing prices were not saved yet on that day, so this cannot be split up'],
  interest: () => ['Interest', 'On cash, bonds, swaps, repos and borrowed shares'],
  dividends: () => ['Dividends', 'Received, less those owed on shares sold short'],
  fees: () => ['Fees', 'For trading'],
  rest: () => ['Everything else', 'All smaller causes'],
};

// Where a profit came from, as a table with bars. The parts add up to the total.
function profitTable(target, parts, sum) {
  const most = Math.max(...parts.map((p) => Math.abs(p.amount)));
  const row = (p) => {
    const [title, about] = CAUSES[p.cause](p);
    const fill = el('i', trend(p.amount));
    fill.style.width = `${(Math.abs(p.amount) / most) * 50}%`;
    return el('tr', '', cell(title), cell(about, 'quiet name'), cell(el('div', 'bar', fill)), cell(signed(p.amount), 'n ' + trend(p.amount)));
  };
  const last = el('tr', '', cell(el('strong', '', 'Together')), cell(''), cell(''), cell(el('strong', '', signed(sum)), 'n ' + trend(sum)));
  table(target, ['Cause', 'What it includes', '', '#Profit'], parts.length ? [...parts.map(row), last] : [], 'Nothing has changed yet.');
}

function valueChart(target, days, height) {
  const at = (d) => new Date(d.date + 'T12:00').getTime();
  const short = (x) => new Date(x).toLocaleDateString([], { day: 'numeric', month: 'short' });
  const points = days.map((d) => ({ x: at(d), y: Number(d.equity), text: amount(d.equity).split('.')[0] }));
  const every = Math.ceil(points.length / 8);
  $(target).hidden = points.length < 2;
  if (points.length > 1) {
    lineChart($(target), {
      label: 'Total value at the end of each day', points, height, xText: (x) => day(new Date(x).toISOString().slice(0, 10)),
      xTicks: () => points.filter((_, i) => (points.length - 1 - i) % every === 0).map((p) => ({ x: p.x, text: short(p.x) })),
      yText: (y) => `${(y / 1000).toLocaleString('en-US', { maximumFractionDigits: 1 })}k`,
    });
  }
}
