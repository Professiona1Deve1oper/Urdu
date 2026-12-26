// The trading screen. It asks the server for everything once a second and shows the answers.
'use strict';

const $ = (id) => document.getElementById(id);
const ticket = $('ticket');
const STATUS = { new: 'Working', partially_filled: 'Partly filled', filled: 'Filled', canceled: 'Canceled', expired: 'Expired', rejected: 'Rejected' };
const isOpen = (order) => order.status === 'new' || order.status === 'partially_filled';
let account = null;
let market = null;
const find = (symbol) => market?.instruments.find((i) => i.symbol === symbol);
let clientOrderId = crypto.randomUUID();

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

// A row of tabs. Each tab is [id, title], and the chosen id is kept on the row itself.
function tabs(target, list, onPick) {
  const pick = (id) => {
    $(target).dataset.value = id;
    [...$(target).children].forEach((tab, i) => tab.setAttribute('aria-selected', list[i][0] === id));
    onPick(id);
  };
  $(target).replaceChildren(...list.map(([id, title]) => {
    const tab = button(title, '', () => pick(id));
    tab.setAttribute('role', 'tab');
    tab.setAttribute('aria-selected', id === list[0][0]);
    return tab;
  }));
  $(target).dataset.value = list[0][0];
}

// ---- Market ----

const PRODUCTS = [['stock', 'Stocks'], ['option', 'Options'], ['future', 'Futures'], ['bond', 'Bonds'], ['swap', 'Swaps'], ['fx', 'Currencies']];
const kindOf = (i) => i.product.type;
const decimals = (i) => i.tick.split('.')[1].length;
// Prices are shown with as many decimals as the product trades in. Averages get two more.
function price(symbol, text, extra = 0) {
  const instrument = find(symbol);
  if (!instrument || !text) return text ? amount(text) : '–';
  const [whole, fraction = ''] = text.split('.');
  const places = decimals(instrument);
  return amount(`${whole}.${fraction.padEnd(places, '0').slice(0, places + extra)}`);
}
const estimate = (number) => number.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 });
const day = (text) => new Date(text + 'T12:00').toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short', year: 'numeric' });

function pick(i, side) {
  const at = side === 'buy' ? i.ask : i.bid;
  const node = button(price(i.symbol, at), `price ${side}`, () => fillTicket(i.symbol, side));
  node.ariaLabel = `${side === 'buy' ? 'Buy' : 'Sell'} ${i.symbol} at ${at}`;
  return node;
}
const nameOf = (i) => button(i.symbol, 'price', () => chartSymbol(i.symbol));
const cell = (content, className = '') => el('td', className, content);

function showMarket(latest) {
  const listed = ({ instruments }) => instruments.map((i) => i.symbol).join();
  const changed = !market || listed(market) !== listed(latest) || market.date !== latest.date;
  const before = market && find(ticket.symbol.value);
  market = latest;
  const now = find(ticket.symbol.value);
  // After a split, or once a contract has ended, the old price on the ticket is far off.
  if (before && before.shares !== now?.shares) ticket.limit_price.value = '';
  $('date').textContent = day(market.date);
  if (changed) fillChoices();
  if (!ticket.limit_price.value && document.activeElement !== ticket.limit_price) ticket.limit_price.value = find(ticket.symbol.value).ask;
  showProducts();
  showCurve();
}

function fillChoices() {
  const symbol = ticket.symbol.value;
  ticket.symbol.replaceChildren(...PRODUCTS.map(([kind, title]) => {
    const group = document.createElement('optgroup');
    group.label = title;
    group.append(...market.instruments.filter((i) => kindOf(i) === kind).map((i) => new Option(i.symbol, i.symbol)));
    return group;
  }));
  ticket.symbol.value = find(symbol) ? symbol : market.instruments.find((i) => kindOf(i) === 'stock').symbol;

  const options = market.instruments.filter((i) => kindOf(i) === 'option');
  keepChoice($('underlying'), [...new Set(options.map((i) => i.product.underlying))].map((s) => [s, s]));
  keepChoice($('expiry'), [...new Set(options.map((i) => i.product.expiry))].sort().map((d) => [d, `Expires ${day(d)}`]));
  keepChoice(splitForm.symbol, market.instruments.filter((i) => kindOf(i) === 'stock').map((i) => [i.symbol, i.symbol]));
  const bonds = market.instruments.filter((i) => kindOf(i) === 'bond');
  keepChoice($('repo-form').symbol, bonds.map((i) => [i.symbol, i.symbol]));
  keepChoice($('repo-form').days, market.rates.repo.map(({ days }) => [days, days === 1 ? '1 day' : `${days} days`]));
  updateTicket();
}
function keepChoice(select, list) {
  const { value } = select;
  select.replaceChildren(...list.map(([id, text]) => new Option(text, id)));
  if (list.some(([id]) => String(id) === value)) select.value = value;
}

const splitForm = $('split');
function showProducts() {
  const kind = $('products').dataset.value;
  $('chain').hidden = kind !== 'option' && kind !== 'strategy';
  $('market').hidden = kind === 'strategy' || kind === 'pair';
  $('pairs').hidden = kind !== 'pair';
  $('smile-box').hidden = kind !== 'option';
  $('swap-note').hidden = kind !== 'swap';
  splitForm.hidden = kind !== 'stock';
  $('strategy').hidden = kind !== 'strategy';
  if (kind === 'strategy') return showStrategy();
  if (kind === 'pair') return showPairs().catch(() => {});
  if (kind === 'option') return showChain();
  const group = (i) => (kind === 'future' ? i.product.underlying : '');
  const end = (i) => i.product.expiry ?? i.product.maturity ?? '';
  const list = market.instruments.filter((i) => kindOf(i) === kind)
    .sort((a, b) => group(a).localeCompare(group(b)) || end(a).localeCompare(end(b)));
  const quotes = (i) => [cell(pick(i, 'sell'), 'n'), cell(pick(i, 'buy'), 'n')];
  const sizes = (i) => cell(`${shares(i.bid_size)} / ${shares(i.ask_size)}`, 'n quiet');
  // The next split or dividend, whichever is first.
  const comingUp = ({ next_split: split, next_dividend: dividend, next_report: report }) => [
    split && [split.date, `Split into ${split.into} on ${day(split.date)}`],
    report && [report.date, `Reports results on ${day(report.date)}`],
    dividend && [dividend.date, `Pays ${dividend.amount} on ${day(dividend.date)}`],
  ].filter(Boolean).sort(([a], [b]) => a.localeCompare(b))[0]?.[1] ?? 'Nothing';
  const change = (i) => {
    const moved = i.last_close && ((Number(i.bid) + Number(i.ask)) / 2 / i.last_close - 1) * 100;
    const node = cell(moved ? `${moved > 0 ? '+' : ''}${moved.toFixed(2)}%` : '–', `n ${moved ? (moved > 0 ? 'up' : 'down') : 'quiet'}`);
    if (i.last_close) node.title = `Closed at ${price(i.symbol, i.last_close)}`;
    return node;
  };
  const [headings, row] = {
    stock: [['Symbol', 'Name', '#Bid', '#Ask', '#On offer', '#Since the close', '#Coming up'], (i) => [cell(i.name, 'quiet'), ...quotes(i), sizes(i), change(i),
      cell(comingUp(i), 'n quiet')]],
    future: [['Symbol', 'Contract', 'Expires', '#Bid', '#Ask', '#On offer', '#One contract', '#Margin'],
      (i) => [cell(i.name.split(',')[0], 'quiet name'), cell(day(i.product.expiry), 'quiet'), ...quotes(i), sizes(i),
        cell(estimate(i.ask * i.multiplier), 'n'), cell(estimate(marginOf(i)), 'n')]],
    bond: [['Symbol', 'Bond', '#Bid', '#Ask', '#Yield', '#Duration', '#DV01', '#Interest so far'],
      (i) => [cell(i.name, 'quiet name'), ...quotes(i), cell(i.bond.yield_to_maturity.toFixed(3) + '%', 'n'),
        cell(i.bond.duration.toFixed(1), 'n'), cell(i.bond.dv01.toFixed(2), 'n'), cell(i.accrued, 'n')]],
    swap: [['Symbol', 'Swap', 'Ends', '#Bid', '#Ask', '#Fixed rate', '#Floating rate', '#Market rate', '#DV01', '#Margin'],
      (i) => [cell(i.name, 'quiet name'), cell(day(i.product.maturity), 'quiet'), ...quotes(i), cell(percent(i.product.fixed_bps / 100), 'n'),
        cell(percent(floatingRate()), 'n'), cell(percent(i.swap.market_rate), 'n'), cell(i.swap.dv01.toFixed(2), 'n'), cell(estimate(marginOf(i)), 'n')]],
    fx: [['Pair', 'Name', '#Bid', '#Ask', '#On offer', '#Margin for 1,000'], (i) => [cell(i.name, 'quiet'), ...quotes(i), sizes(i), cell(estimate(marginOf(i)), 'n')]],
  }[kind];
  table('market', headings, list.map((i) => el('tr', '', cell(nameOf(i)), ...row(i))), 'Nothing trades here now.');
}
const percent = (rate) => rate.toFixed(2) + '%';
const floatingRate = () => market.rates.curve[0].rate;
const marginOf = (i) => (i.ask * i.multiplier * i.product.margin_bps) / 10_000;

function showChain() {
  const [underlying, expiry] = [$('underlying').value, $('expiry').value];
  const stock = find(underlying);
  $('spot').textContent = `${underlying} trades at ${stock.bid} / ${stock.ask}. One contract covers 100 shares.`;
  const list = market.instruments.filter((i) => kindOf(i) === 'option' && i.product.underlying === underlying && i.product.expiry === expiry);
  const strikes = [...new Set(list.map((i) => Number(i.product.strike)))].sort((a, b) => a - b);
  const rows = strikes.map((strike) => {
    const side = (kind) => list.find((i) => i.product.kind === kind && Number(i.product.strike) === strike);
    const [call, put] = [side('call'), side('put')];
    const greeks = (i) => [cell(i.greeks.delta.toFixed(2), 'n quiet'), cell(i.volatility.toFixed(1) + '%', 'n quiet')];
    const theta = (i) => cell((i.greeks.theta * 100).toFixed(2), 'n quiet');
    return el('tr', '', theta(call), ...greeks(call), cell(pick(call, 'sell'), 'n'), cell(pick(call, 'buy'), 'n'),
      cell(strike.toFixed(2), 'strike'), cell(pick(put, 'sell'), 'n'), cell(pick(put, 'buy'), 'n'), ...greeks(put), theta(put));
  });
  const wide = (text, span) => { const th = el('th', 'group', text); th.colSpan = span; return th; };
  const headings = ['A day costs', 'Delta', 'Volatility', 'Bid', 'Ask', 'Strike', 'Bid', 'Ask', 'Delta', 'Volatility', 'A day costs'];
  show('market', el('table', '', el('thead', '', el('tr', '', wide('Calls', 5), el('th', ''), wide('Puts', 5)),
    el('tr', '', ...headings.map((h) => el('th', h === 'Strike' ? 'group' : 'n', h)))), el('tbody', '', ...rows)));
  const report = stock.next_report;
  const inPrice = report?.date <= expiry;
  $('report').textContent = report ? `${underlying} reports its results before trading starts on ${day(report.date)}. That typically moves it ${report.typical_move}% up or down. ${inPrice
    ? 'The options above cost extra for that, and lose the extra part at once when the results are out, so you can guess the direction right and still lose.'
    : 'The options above end before that, so it is not in their price.'}` : '';
  showVolatility(underlying).catch(console.error);
  const points = list.filter((i) => i.product.kind === 'call')
    .map((i) => ({ x: Number(i.product.strike), y: i.volatility, text: i.volatility.toFixed(1) + '%' })).sort((a, b) => a.x - b.x);
  lineChart($('smile'), {
    label: 'Volatility by strike price', points, dots: true, xText: (x) => `strike ${x.toFixed(2)}`, yText: (y) => y.toFixed(1) + '%',
    xTicks: () => points.map((p) => ({ x: p.x, text: p.x.toFixed(0) })),
  });
}

async function showVolatility(symbol) {
  const { now, usual, evenings } = await api('GET', `/market/volatility/${symbol}`);
  if (symbol !== $('underlying').value) return;
  $('volatile-stock').textContent = symbol;
  const night = now / Math.sqrt(252);
  const level = Math.abs(now / usual - 1) < 0.03 ? 'about as usual' : `${now > usual ? 'more' : 'less'} than the usual ${usual.toFixed(0)}%`;
  $('volatility-now').textContent = `Apart from results, volatility is ${now.toFixed(1)}% a year, ${level}. On two of three days, that means a move of less than ${night.toFixed(1)}%. The higher it is, the more all options cost.`;
  const points = [...evenings, { date: market.date, volatility: now }].slice(-60).map((e) => ({ x: new Date(e.date + 'T12:00').getTime(), y: e.volatility, text: e.volatility.toFixed(1) + '%' }));
  $('volatility-days').hidden = points.length < 2;
  if (points.length < 2) return;
  const every = Math.ceil(points.length / 8);
  const short = (x) => new Date(x).toLocaleDateString([], { day: 'numeric', month: 'short' });
  lineChart($('volatility-days'), {
    label: `Volatility of ${symbol} at the end of each day, and now`, points, xText: short, yText: (y) => y.toFixed(1) + '%',
    xTicks: () => points.filter((_, i) => (points.length - 1 - i) % every === 0).map((p) => ({ x: p.x, text: short(p.x) })),
  });
}

// ---- Strategies ----

// Each part is [kind, steps away from the current price, quantity], where a step is one strike.
const HELD = 'held';
const STRATEGIES = {
  covered: ['Covered call', 'You own the shares and sell the right to buy them higher up. You earn a little extra, but give up large gains.', [['stock', 0, 1], ['call', 1, -1]]],
  protective: ['Protective put', 'Insurance for your shares. You pay a little, and below the strike price you lose nothing more.', [['stock', 0, 1], ['put', -1, 1]]],
  long_call: ['Long call', 'You expect a rise. You can lose only what you paid.', [['call', 0, 1]]],
  long_put: ['Long put', 'You expect a fall. You can lose only what you paid.', [['put', 0, 1]]],
  bull: ['Bull call spread', 'You expect a modest rise. Selling the higher call makes it cheaper, and limits the profit.', [['call', 0, 1], ['call', 2, -1]]],
  bear: ['Bear put spread', 'You expect a modest fall. Selling the lower put makes it cheaper, and limits the profit.', [['put', 0, 1], ['put', -2, -1]]],
  straddle: ['Straddle', 'You expect a big move, but do not know which way.', [['call', 0, 1], ['put', 0, 1]]],
  strangle: ['Strangle', 'Like a straddle, but cheaper, and it needs an even bigger move.', [['call', 1, 1], ['put', -1, 1]]],
  condor: ['Iron condor', 'You expect the price to stay where it is. You are paid up front, and the outer options limit the loss.', [['put', -2, 1], ['put', -1, -1], ['call', 1, -1], ['call', 2, 1]]],
  butterfly: ['Butterfly', 'You expect the price to end up very close to the middle strike. It is cheap, and it rarely pays in full.', [['call', -1, 1], ['call', 0, -2], ['call', 1, 1]]],
  [HELD]: ['What I hold now', 'Your shares and options in this stock together.', []],
};
$('template').replaceChildren(...Object.entries(STRATEGIES).map(([id, [title]]) => new Option(title, id)));
let strategyId = crypto.randomUUID();

function strategyLegs() {
  const [underlying, expiry] = [$('underlying').value, $('expiry').value];
  const options = market.instruments.filter((i) => kindOf(i) === 'option' && i.product.underlying === underlying && i.product.expiry === expiry);
  const strikes = [...new Set(options.map((i) => Number(i.product.strike)))].sort((a, b) => a - b);
  const now = Number(find(underlying).ask);
  const middle = strikes.reduce((best, s, i) => (Math.abs(s - now) < Math.abs(strikes[best] - now) ? i : best), 0);
  const count = Math.max(1, Math.floor(Number($('contracts').value) || 1));
  return STRATEGIES[$('template').value][2].map(([kind, steps, qty]) => (kind === 'stock'
    ? { symbol: underlying, qty: qty * 100 * count }
    : { symbol: options.find((i) => i.product.kind === kind && Number(i.product.strike) === strikes[middle + steps])?.symbol, qty: qty * count }));
}

async function showStrategy() {
  const id = $('template').value;
  const underlying = $('underlying').value;
  const stock = find(underlying);
  $('spot').textContent = `${underlying} trades at ${stock.bid} / ${stock.ask}.`;
  $('strategy-note').textContent = STRATEGIES[id][1];
  $('contracts-label').hidden = $('trade-strategy').hidden = id === HELD;
  const legs = strategyLegs();
  let payoff;
  try {
    if (legs.some((leg) => !leg.symbol)) throw new Error('There are not enough strike prices around the current price. More are added when a day ends.');
    payoff = id === HELD
      ? await api('GET', `/accounts/${account}/payoff?underlying=${underlying}`)
      : await api('POST', '/strategies/preview', { legs });
  } catch (error) {
    $('strategy-note').textContent = id === HELD ? `You have no ${underlying} shares or options.` : error.message;
    for (const part of ['strategy-legs', 'strategy-totals', 'payoff']) $(part).replaceChildren();
    return;
  }
  if (id !== $('template').value || underlying !== $('underlying').value) return;
  $('strategy-legs').hidden = id === HELD;
  table('strategy-legs', ['Part', '', '#Quantity', '#Price'], legs.map(({ symbol, qty }) => el('tr', '',
    cell(symbol), cell(qty > 0 ? 'Buy' : 'Sell', qty > 0 ? 'buy' : 'sell'), cell(shares(Math.abs(qty)), 'n'),
    cell(qty > 0 ? find(symbol).ask : find(symbol).bid, 'n'))), '');
  const paid = payoff.cost[0] === '-' ? ['You receive', amount(payoff.cost.slice(1))] : ['You pay', amount(payoff.cost)];
  show('strategy-totals', el('dl', 'totals-row', total(...paid),
    total('Most you can gain', payoff.best === null ? 'No limit' : estimate(payoff.best)),
    total('Most you can lose', payoff.worst === null ? 'No limit' : estimate(Math.max(0, -payoff.worst)), payoff.worst === null ? 'down' : ''),
    total('Breaks even at', payoff.break_evens.map((at) => at.toFixed(2)).join(' and ') || 'Never'),
    total('Chance of a profit', payoff.chance_of_profit === null ? '–' : `about ${payoff.chance_of_profit.toFixed(0)}%`)));
  const { points } = payoff;
  lineChart($('payoff'), {
    label: 'Profit at expiry for each price of the stock',
    points: points.map((p) => ({ x: p.price, y: p.at_expiry, text: `${profitText(p.at_expiry)} at expiry` })),
    second: points.map((p) => ({ x: p.price, y: p.today })),
    marks: [], lines: [{ y: 0, text: '' }], endText: 'At expiry',
    xTicks: (low, high, width) => ticks(low, high, roundStep(high - low, Math.max(3, width / 110))).map((x) => ({ x, text: x.toFixed(0) })),
    xText: (x) => `if ${underlying} is at ${x.toFixed(2)}, and ${profitText(points.find((p) => p.price === x).today)} today`,
    yText: (y) => Math.round(y).toLocaleString('en-US'),
  });
}
$('template').onchange = $('contracts').oninput = () => { $('strategy-message').textContent = ''; showStrategy(); };
$('trade-strategy').onclick = async () => {
  const message = $('strategy-message');
  try {
    const orders = await api('POST', '/strategies', { account, client_order_id: strategyId, legs: strategyLegs() });
    message.className = '';
    message.textContent = `Done: orders ${orders.map((o) => '#' + o.id).join(', ')}`;
    strategyId = crypto.randomUUID();
  } catch (error) {
    message.className = 'down';
    message.textContent = error.message;
    if (!(error instanceof TypeError)) strategyId = crypto.randomUUID();
  }
  await refresh();
};

// ---- Pairs ----

const pairForm = $('pair');
let pairId = crypto.randomUUID();
// Until someone types a quantity for the second stock, it follows the first one.
let isBalanced = true;

function showPairForm() {
  const stocks = market.instruments.filter((i) => kindOf(i) === 'stock').map((i) => i.symbol);
  if (!pairForm.first.options.length) {
    for (const [i, name] of ['first', 'second'].entries()) {
      pairForm[name].replaceChildren(...stocks.map((symbol) => new Option(symbol)));
      pairForm[name].value = ['NOVA', 'ATLS'][i];
    }
  }
  const [first, second] = [find(pairForm.first.value), find(pairForm.second.value)];
  const isBuy = pairForm.side.value === 'buy';
  const middle = (i) => (Number(i.bid) + Number(i.ask)) / 2;
  const [a, b] = [pairForm.first_qty.value * middle(first), pairForm.second_qty.value * middle(second)];
  if (isBalanced) pairForm.second_qty.value = Math.max(1, Math.round(a / middle(second)));
  $('pair-other').textContent = isBuy ? 'and sell' : 'and buy';
  $('pair-limit').textContent = `when the ratio is at ${isBuy ? 'most' : 'least'}`;
  $('pair-title').textContent = `Price of ${first.symbol} divided by price of ${second.symbol}`;
  const [up, down] = isBuy ? [first.symbol, second.symbol] : [second.symbol, first.symbol];
  const uneven = !isBalanced && Math.abs(a / b - 1) > 0.05 ? ` The two sides are worth ${estimate(a)} and ${estimate(b)}, so you also bet on the whole market.` : '';
  const ratio = isBuy ? first.ask / second.bid : first.bid / second.ask;
  $('pair-note').textContent = first === second ? 'Choose two different stocks.'
    : `You earn if ${up} does better than ${down}, even if both fall. You would get a ratio of ${ratio.toFixed(4)} now. Both sides trade together or not at all.${uneven}`;
}

const pairText = (p) => `${p.side === 'buy' ? 'Buy' : 'Sell'} ${shares(p.first_qty)} ${p.first}, ${p.side === 'buy' ? 'sell' : 'buy'} ${shares(p.second_qty)} ${p.second}`;
const ratioText = (ratio) => Number(ratio).toFixed(4);
const pairLimit = (p) => `${ratioText(p.limit)} or ${p.side === 'buy' ? 'lower' : 'higher'}`;

async function showPairs() {
  showPairForm();
  const [wanted, first, second] = [account, pairForm.first.value, pairForm.second.value];
  const [list, chart] = await Promise.all([api('GET', `/pairs?account=${wanted}`), api('GET', `/pairs/chart?account=${wanted}&first=${first}&second=${second}`)]);
  if (wanted !== account || first !== pairForm.first.value || second !== pairForm.second.value) return;
  const { points, trades } = chart;
  const now = Number(points.at(-1)?.price);
  const waiting = list.filter((p) => p.status === 'waiting' && p.first === first && p.second === second);
  lineChart($('ratio'), {
    label: `${first} divided by ${second}`,
    points: points.map((p) => ({ x: p.at, y: Number(p.price), text: ratioText(p.price) })),
    marks: trades.map((t) => ({ x: Math.min(t.at, points.at(-1).at), y: Number(t.ratio), up: t.side === 'buy', text: `Pair #${t.pair} traded at ${ratioText(t.ratio)}` })),
    lines: waiting.filter((p) => Math.abs(p.limit / now - 1) < 0.02).map((p) => ({ y: Number(p.limit), text: `Pair #${p.id} at ${ratioText(p.limit)}` })),
    xTicks: timeTicks, xText: (x) => clock(x), yText: (y) => y.toFixed(4),
  });
  const status = (p) => (p.status === 'waiting' ? 'Waiting' : p.status === 'traded' ? `Traded as orders ${p.orders.map((id) => '#' + id).join(' and ')}` : `Ended: ${p.reason}`);
  table('pair-list', ['Pair', 'What', '#Ratio wanted', '#Ratio traded', 'Status', ''], list.map((p) => el('tr', '',
    cell('#' + p.id), cell(pairText(p)), cell(p.limit ? pairLimit(p) : 'Any', 'n'), cell(p.ratio ? ratioText(p.ratio) : '–', 'n'), cell(status(p)),
    cell(p.status === 'waiting' ? button('Cancel', 'small', () => act(() => api('POST', `/pairs/${p.id}/cancel`)))
      : p.status === 'traded' ? button('Reverse', 'small', () => reversePair(p)) : '', 'n'))), 'No pairs yet.');
}

// Fills in the pair that would undo this one. Nothing is sent until the button is pressed.
function reversePair(p) {
  isBalanced = false;
  for (const name of ['first', 'second']) pairForm[name].value = p[name];
  [pairForm.first_qty.value, pairForm.second_qty.value] = p.undo;
  pairForm.side.value = p.side === 'buy' ? 'sell' : 'buy';
  pairForm.limit.value = $('pair-message').textContent = '';
  showPairs();
  pairForm.limit.focus();
}
pairForm.oninput = (event) => {
  if (event.target === pairForm.second_qty) isBalanced = false;
  if ([pairForm.first, pairForm.second, pairForm.first_qty].includes(event.target)) isBalanced = true;
  if ([pairForm.first, pairForm.second, pairForm.side].includes(event.target)) pairForm.limit.value = '';
  $('pair-message').textContent = '';
  showPairs().catch(console.error);
};
pairForm.onsubmit = async (event) => {
  event.preventDefault();
  const message = $('pair-message');
  const { side, first, second, first_qty, second_qty, limit } = Object.fromEntries(new FormData(pairForm));
  try {
    const pair = await api('POST', '/pairs', { account, client_order_id: pairId, side, first, second, first_qty: Number(first_qty), second_qty: Number(second_qty), limit: limit || null });
    message.className = pair.status === 'ended' ? 'down' : '';
    message.textContent = pair.status === 'traded' ? `Done: traded at ${ratioText(pair.ratio)}` : pair.status === 'waiting' ? `Pair #${pair.id} is waiting` : pair.reason;
    pairId = crypto.randomUUID();
  } catch (error) {
    message.className = 'down';
    message.textContent = error.message;
    if (!(error instanceof TypeError)) pairId = crypto.randomUUID();
  }
  await refresh();
};

const term = (years) => (years < 1 ? `${years * 12}M` : `${years}Y`);
function showCurve() {
  // Square roots give the short end of the curve enough room to read.
  const points = market.rates.curve.map(({ years, rate }) => ({ x: Math.sqrt(years), y: rate, text: rate.toFixed(2) + '%', term: term(years) }));
  const at = (x) => points.find((p) => p.x === x)?.term;
  lineChart($('curve'), { label: 'Yield curve', points, dots: true, xTicks: () => points.map((p) => ({ x: p.x, text: p.term })), xText: at, yText: (y) => y.toFixed(2) });
  if ($('curve-table').open) table('curve-rows', ['Time', '#Rate'], points.map((p) => el('tr', '', cell(p.term), cell(p.text, 'n'))), '');
}

function fillTicket(symbol, side) {
  const quote = find(symbol);
  chartSymbol(symbol);
  ticket.side.value = side;
  ticket.limit_price.value = side === 'buy' ? quote.ask : quote.bid;
  updateTicket();
  ticket.qty.focus();
}

let charted;
function chartSymbol(symbol) {
  ticket.symbol.value = symbol;
  if (charted !== symbol) {
    charted = symbol;
    ticket.limit_price.value = ticket.side.value === 'buy' ? find(symbol).ask : find(symbol).bid;
    ticket.stop_price.value = '';
  }
  $('chart').chartState = undefined;
  updateTicket();
  refresh();
}

const LEVELS = 6;

// The most expensive offers are at the top, so the two sides meet in the middle.
function showBook({ symbol, bids, asks, auction }) {
  const stock = kindOf(find(symbol)) === 'stock';
  $('auction').hidden = !stock;
  if (stock && auction) {
    const more = auction.buying - auction.selling;
    $('auction').textContent = `Closing auction so far: ${shares(auction.qty)} would trade at ${price(symbol, auction.price)}. ${more ? `There is ${more > 0 ? 'demand' : 'supply'} for ${shares(Math.abs(more))} more at that price.` : 'Demand and supply match.'}`;
  } else {
    $('auction').textContent = 'Closing auction so far: buyers and sellers do not agree on a price.';
  }
  const [buyers, sellers] = [bids.slice(0, LEVELS), asks.slice(0, LEVELS)];
  const most = Math.max(...[...buyers, ...sellers].map((level) => level.qty));
  const line = (side) => (level, i) => {
    const size = cell(shares(level.qty), 'size');
    size.style.setProperty('--share', `${(level.qty / most) * 100}%`);
    // Those who want to buy are who you can sell to.
    const pickPrice = button(price(symbol, level.price), `price ${side}`, () => {
      fillTicket(symbol, side);
      ticket.limit_price.value = level.price;
      updateTicket();
    });
    pickPrice.ariaLabel = `${side === 'buy' ? 'Buy' : 'Sell'} at ${level.price}`;
    return el('tr', (side === 'buy' ? 'asks' : 'bids') + (side === 'sell' && i === 0 ? ' first-bid' : ''),
      size, cell(pickPrice, 'n'), cell(level.own ? shares(level.own) : '', 'n'));
  };
  $('book-title').textContent = `${symbol} order book`;
  const gap = asks.length && bids.length ? Number(asks[0].price) - Number(bids[0].price) : null;
  // Only an account's own two orders can cross.
  $('spread').textContent = gap > 0 ? `Gap ${gap.toFixed(decimals(find(symbol)))}` : '';
  $('book').replaceChildren(...sellers.map(line('buy')).reverse(), ...buyers.map(line('sell')));
}

let alerts = [];
let shownAlerts;
let shownHedges;
const setHedge = (symbol, band) => api('POST', `/accounts/${account}/hedge`, { symbol, band });
function showHedges(hedges) {
  const form = $('hedge-form');
  if (!form.symbol.options.length) form.symbol.replaceChildren(...market.instruments.filter((i) => kindOf(i) === 'stock').map((i) => new Option(i.symbol)));
  if (JSON.stringify(hedges) === shownHedges) return;
  shownHedges = JSON.stringify(hedges);
  $('hedges').replaceChildren(...hedges.map((h) => {
    const off = button('Turn off', '', () => act(() => setHedge(h.symbol, null)));
    off.ariaLabel = `Turn off hedging ${h.symbol}`;
    return el('li', '', h.stopped ? `${h.symbol}: stopped, ${h.stopped}` : `${h.symbol}: trades from ${shares(h.band)} ${h.band === 1 ? 'share' : 'shares'}`, off);
  }));
}
$('hedge-form').onsubmit = async (event) => {
  event.preventDefault();
  const form = event.target;
  $('hedge-message').textContent = '';
  try {
    await setHedge(form.symbol.value, Number(form.band.value));
  } catch (error) {
    $('hedge-message').textContent = error.message;
  }
  await refresh();
};
const alertText = (a) => `${a.symbol} ${a.rises ? 'rises' : 'falls'} to ${price(a.symbol, a.price, 4)}`;
const removeAlert = (a) => act(() => api('POST', `/alerts/${a.id}/remove`));
function showAlerts(list, hedges) {
  showHedges(hedges);
  // Drawing them again only when they change keeps the focus on a button, and screen readers calm.
  const stopped = hedges.filter((h) => h.stopped);
  if (JSON.stringify([list, stopped]) === shownAlerts) return;
  shownAlerts = JSON.stringify([list, stopped]);
  alerts = list;
  $('waiting-alerts').replaceChildren(...alerts.filter((a) => !a.reached_at).map((a) => {
    const remove = button('✕', '', () => removeAlert(a));
    remove.ariaLabel = `Remove the alert: ${alertText(a)}`;
    return el('li', '', alertText(a), remove);
  }));
  const reached = alerts.filter((a) => a.reached_at);
  $('reached').hidden = !reached.length && !stopped.length;
  $('reached').replaceChildren(...stopped.map((h) => el('li', '', `Hedging ${h.symbol} has stopped: ${h.stopped}`,
    button('Try again', '', () => act(() => setHedge(h.symbol, h.band))), button('Turn off', '', () => act(() => setHedge(h.symbol, null))))), ...reached.map((a) => el('li', '',
    `${a.symbol} ${a.rises ? 'rose' : 'fell'} to ${price(a.symbol, a.price, 4)} at ${clock(a.reached_at)}`,
    ...(find(a.symbol) ? [button('Show chart', '', () => chartSymbol(a.symbol))] : []),
    button('Dismiss', '', () => removeAlert(a)))));
}
$('alert').onsubmit = async (event) => {
  event.preventDefault();
  const input = $('alert-price');
  try {
    await api('POST', '/alerts', { account, symbol: ticket.symbol.value, price: input.value });
    input.value = '';
    $('alert-message').textContent = '';
  } catch (error) {
    $('alert-message').textContent = error.message;
  }
  await refresh();
};

function showChart({ symbol, points, trades, orders }) {
  $('alert-label').textContent = `Tell me when ${symbol} reaches`;
  const instrument = find(symbol);
  const named = ['stock', 'fx'].includes(instrument && kindOf(instrument));
  $('chart-title').textContent = named ? `${symbol} · ${instrument.name}` : instrument?.name ?? symbol;
  const now = Number(points.at(-1)?.price);
  const lines = [...orders, ...alerts.filter((a) => a.symbol === symbol && !a.reached_at)]
    .flatMap((o) => ('rises' in o ? [['Alert', o.price]] : o.type === 'exit' ? [['Take profit', o.limit_price], ['Stop loss', o.stop_price]] : isWaiting(o) ? [['Stop', o.stop_price]] : [['Limit', o.limit_price]]))
    // A line far from the price would squash the chart flat. The orders table still shows it.
    .filter(([, price]) => price && Math.abs(price / now - 1) < 0.02)
    .map(([kind, price]) => ({ y: Number(price), text: `${kind} ${price}` }));
  const describeTrade = (t) => `${t.side === 'buy' ? 'Bought' : 'Sold'} ${shares(t.qty)} at ${price(symbol, t.price)}`;
  lineChart($('chart'), {
    label: `${symbol} price`,
    points: points.map((p) => ({ x: p.at, y: Number(p.price), text: price(symbol, p.price, 1) })),
    marks: trades.map((t) => ({ x: Math.min(t.at, points.at(-1).at), y: Number(t.price), up: t.side === 'buy', text: describeTrade(t) })),
    lines, xTicks: timeTicks, xText: (x) => clock(x), yText: (y) => y.toFixed(instrument ? decimals(instrument) : 2),
  });
  if (!$('chart-table').open) return;
  const minutes = points.filter((p, i) => i === points.length - 1 || Math.floor(p.at / 60_000) !== Math.floor(points[i + 1].at / 60_000));
  const rows = [
    ...minutes.map((p) => [p.at, `Price ${price(symbol, p.price, 1)}`]),
    ...trades.map((t) => [t.at, describeTrade(t)]),
    ...lines.map((line) => [points.at(-1).at, `${line.text.startsWith('Alert') ? 'Waiting' : 'Open order'}: ${line.text}`]),
  ].sort((a, b) => b[0] - a[0]);
  table('chart-rows', ['Time', 'What'], rows.map(([at, text]) => el('tr', '', el('td', '', clock(at)), el('td', '', text))), 'No prices yet.');
}
ticket.symbol.onchange = () => chartSymbol(ticket.symbol.value);
$('chart-table').ontoggle = () => refresh();

function showAccount(a) {
  const short = (limit) => (limit ? amount(limit).replace(/\.00$/, '') : '–');
  show('totals', el('dl', 'totals-row',
    total('Total value', amount(a.equity)),
    total('Profit today', signed(a.profit_today), trend(a.profit_today)),
    total('Profit this week', signed(a.profit_this_week), trend(a.profit_this_week)),
    total('Free to use', amount(a.buying_power), trend(a.buying_power) === 'down' ? 'down' : ''),
    total('Margin set aside', amount(a.margin)),
    total('Held for open orders', amount(a.reserved)),
    total('Unrealized profit', signed(a.unrealized), trend(a.unrealized)),
    total('Realized profit', signed(a.realized), trend(a.realized)),
    total('Interest', signed(a.interest), trend(a.interest)),
    total('Dividends', signed(a.dividends), trend(a.dividends)),
    ...(Number(a.borrowed) ? [total('Borrowed', amount(a.borrowed))] : []),
    total('Fees paid', amount(a.fees)),
    total('Loss limit, day / week', a.limits.max_daily_loss || a.limits.max_weekly_loss ? `${short(a.limits.max_daily_loss)} / ${short(a.limits.max_weekly_loss)}` : 'None'),
  ));
  limits = a.limits;
  $('halted').hidden = !a.halted && !a.stopped;
  $('halted').textContent = a.halted ? `Trading is halted: ${a.halted}`
    : a.stopped ? `Trading is stopped for ${a.stopped_for === 'week' ? 'this week' : 'today'}: ${a.stopped}. You can still close positions.` : '';
  $('halt').textContent = a.halted ? 'Resume trading' : 'Halt trading';
  $('halt').dataset.halted = a.halted ? 'yes' : '';
  const held = a.positions.filter((p) => p.qty !== 0);
  table('positions', ['Symbol', '#Quantity', '#Average price', '#Value', '#Margin', '#Unrealized', '#Realized', ''],
    held.map((p) => el('tr', '',
      cell(el('div', '', button(p.symbol, 'price', () => chartSymbol(p.symbol)), tonight(p))), cell(shares(p.qty), 'n'), cell(price(p.symbol, p.avg_cost, 2), 'n'),
      cell(amount(p.market_value), 'n'), cell(amount(p.margin), 'n'), cell(signed(p.unrealized), 'n ' + trend(p.unrealized)),
      cell(signed(p.realized), 'n ' + trend(p.realized)), cell(el('div', 'pair-of-buttons', p.qty > 0 && /[1-9]/.test(p.worth_now ?? '') ? button('Use', 'small', () => useOption(p)) : '', button('Close', 'small', () => closePosition(p))), 'n'))),
    'No positions yet. Negative quantities are short positions.');
  $('positions').dataset.held = JSON.stringify(Object.fromEntries(held.map((p) => [p.symbol, p.qty])));
}

// Options can be used on any day, by whoever holds them.
function tonight(p) {
  if (!p.use_tonight) return '';
  return el('div', 'quiet tonight', p.qty > 0 ? 'Better used today than kept until tomorrow' : 'Will probably be used against you tonight');
}

async function useOption(p) {
  const { bid, multiplier } = find(p.symbol);
  const worth = (each) => amount((each * multiplier * p.qty).toFixed(2));
  if (!confirm(`Use ${p.symbol} now? It pays ${worth(p.worth_now)}. Selling at the current price brings ${worth(bid)}, less a fee.`)) return;
  await act(() => api('POST', `/accounts/${account}/use`, { symbol: p.symbol, qty: p.qty }));
}

// Fills in the order that would close a position. Nothing is sent until the button is pressed.
function closePosition(position) {
  fillTicket(position.symbol, position.qty > 0 ? 'sell' : 'buy');
  ticket.qty.value = Math.abs(position.qty);
  ticket.type.value = 'market';
  updateTicket();
}

const isWaiting = (order) => isOpen(order) && order.stop_price && !order.triggered && order.type !== 'exit';
function priceOf(order) {
  if (order.type === 'exit') {
    const parts = [['profit at', order.limit_price], ['stop at', order.stop_price], ['trailing by', order.trail]];
    return parts.filter(([, at]) => at).map(([text, at]) => `${text} ${price(order.symbol, at)}`).join(', ') || 'Market';
  }
  const limit = order.limit_price ? price(order.symbol, order.limit_price) : 'Market';
  return order.stop_price ? `${limit}, stop ${price(order.symbol, order.stop_price)}` : limit;
}

function showOrders(orders) {
  table('orders', ['Order', 'Side', 'Symbol', '#Filled', '#Price', '#Average price', 'Status', '', ''],
    orders.map((o) => el('tr', '',
      el('td', '', button('#' + o.id, 'small', () => showDetails(o.id))),
      el('td', o.side, o.side === 'buy' ? 'Buy' : 'Sell'), el('td', '', o.symbol),
      el('td', 'n', `${shares(o.filled)} of ${shares(o.qty)}`), el('td', 'n', priceOf(o)),
      el('td', 'n', price(o.symbol, o.avg_price, 2)), el('td', '', isWaiting(o) ? 'Waiting for stop' : o.time_in_force === 'close' && isOpen(o) ? 'Waiting for the close' : o.spread_seconds && isOpen(o) ? 'Spreading' : STATUS[o.status]),
      el('td', 'reason', o.reason || ''),
      el('td', 'n', isOpen(o) ? button('Cancel', 'small', () => act(() => api('POST', `/orders/${o.id}/cancel`))) : ''))),
    'No orders to show.');
}

function describe({ event: e }) {
  const at = (pricing) => {
    if (pricing === 'market') return 'at the market price';
    if (pricing.limit) return `at ${pricing.limit} or better`;
    if (pricing.exit) {
      const { target, stop, trail } = pricing.exit;
      return ['to close', target && `at a profit from ${target}`, stop && `at a loss from ${stop}`, trail && `trailing by ${trail}`].filter(Boolean).join(', ');
    }
    const { stop, limit } = pricing.stop;
    return `when the price reaches ${stop}, ${limit ? `at ${limit} or better` : 'at the market price'}`;
  };
  switch (e.type) {
    case 'order_accepted': return `${e.request.parent ? `Placed to protect order #${e.request.parent}` : e.request.client_order_id.startsWith('hedge ') ? 'Placed to hedge' : 'Accepted'}: ${e.request.side} ${shares(e.request.qty)} ${e.request.symbol} ${e.request.time_in_force !== 'close' ? at(e.request.pricing) : e.request.pricing === 'market' ? 'at the closing price' : `at the close, ${at(e.request.pricing)}`}${e.request.spread_seconds ? `, spread over ${e.request.spread_seconds / 60} minutes`.replace(/ 1 minutes$/, ' 1 minute') : ''}${e.request.show_qty ? `, showing ${shares(e.request.show_qty)} at a time` : ''}${e.request.wait_only ? ', only waiting' : ''}${e.request.block ? `, shared with other accounts as block #${e.request.block}` : ''}`;
    case 'order_rejected': return `Rejected: ${e.reason}`;
    case 'order_amended': return `Changed to ${shares(e.qty)} ${at(e.pricing)}`;
    case 'order_triggered': return `Stop price reached: the market is at ${e.price}`;
    case 'stop_moved': return `Stop moved to ${e.stop}`;
    case 'order_filled': return `Filled ${shares(e.qty)} at ${e.price}, ${e.waited ? 'no fee because it waited' : `fee ${e.fee}`}${/[1-9]/.test(e.accrued) ? `, bond interest ${e.accrued}` : ''}${e.with ? `, with order #${e.with} of another account` : ''}${e.auction ? ', in the closing auction' : ''}`;
    case 'order_canceled': return `Canceled: ${e.reason}`;
    case 'order_expired': return `Expired: ${e.reason}`;
    case 'account_opened': return `Account opened with ${amount(e.deposit)}`;
    case 'loss_limit_set': return `${e.period === 'week' ? 'Weekly' : 'Daily'} loss limit ${e.limit ? `set to ${amount(e.limit)}` : 'removed'}`;
    case 'rules_set': return `Rules changed: ${e.max_share_pct ? `at most ${e.max_share_pct}% in one share or bond` : 'no limit on one share or bond'}, ${e.banned.length ? `no trading in ${e.banned.join(', ')}` : 'everything may be traded'}`;
    case 'loss_limit_reached': return `Stopped for the ${e.period ?? 'day'} after losing ${amount(e.loss)}. The limit is ${amount(e.limit)}`;
    case 'trading_halted': return `Trading halted: ${e.reason}`;
    case 'trading_resumed': return 'Trading resumed';
    case 'margin_called': return `Margin call: ${amount(e.shortfall)} short, so positions are being closed`;
    case 'position_settled': return `${e.symbol} settled for the day at ${e.price}`;
    case 'option_used': return e.sold ? `${shares(e.qty)} ${e.symbol} that you sold ${e.qty === 1 ? 'was' : 'were'} used by the holders. You paid ${e.price} for each share` : `You used ${shares(e.qty)} ${e.symbol} and were paid ${e.price} for each share`;
    case 'position_expired': return `${e.symbol} ended and was paid out at ${e.price}`;
    case 'interest_paid': return `Interest on your cash: ${signed(e.amount)}`;
    case 'swap_interest_paid': return `${e.symbol} ${e.amount[0] === '-' ? 'charged' : 'paid'} interest, with the floating rate at ${percent(e.floating_bps / 100)}: ${signed(e.amount)}`;
    case 'coupon_paid': return `${e.symbol} paid ${amount(e.amount)} interest`;
    case 'order_split': return `The stock was split, and 1 became ${e.into}. The order goes on for ${e.symbol} ${at(e.pricing)}`;
    case 'position_split': return e.to === e.symbol ? `${e.symbol} was split: each share became ${e.into}` : `The stock behind ${e.symbol} was split: each contract became ${e.into}, now called ${e.to}`;
    case 'alert_set': return `Alert set for when ${alertText(e)}`;
    case 'alert_reached': return `Alert: ${e.symbol} ${e.rises ? 'rose' : 'fell'} to ${e.price}`;
    case 'alert_removed': return `Alert for ${e.symbol} at ${e.price} removed`;
    case 'alert_split': return `The stock was split, so an alert now watches for ${e.symbol} at ${e.price}`;
    case 'pair_placed': return `Pair #${e.pair} placed. ${pairText(e.request)}${e.request.limit ? `, at a ratio of ${pairLimit(e.request)}` : ', at any ratio'}`;
    case 'pair_traded': return `Pair #${e.pair} traded: ${e.first} against ${e.second} at a ratio of ${ratioText(e.ratio)}`;
    case 'pair_ended': return `Pair #${e.pair}, ${e.first} against ${e.second}, ended: ${e.reason}`;
    case 'pair_split': return `A stock was split, so pair #${e.pair} goes on with ${shares(e.first_qty)} ${e.first} and ${shares(e.second_qty)} ${e.second}${e.limit ? `, at a ratio of ${ratioText(e.limit)}` : ''}`;
    case 'hedge_set': return e.band ? `Hedging ${e.symbol} automatically, from ${shares(e.band)} ${e.band === 1 ? 'share' : 'shares'}` : `Hedging ${e.symbol} turned off`;
    case 'hedge_stopped': return `Hedging ${e.symbol} stopped: ${e.reason}`;
    case 'dividend_paid': return `${e.symbol} ${e.amount[0] === '-' ? 'dividend owed on your short position' : 'paid a dividend'}: ${signed(e.amount)}`;
    case 'repo_opened': return `Repo #${e.repo.id}: ${e.repo.direction === 'borrow' ? 'borrowed' : 'lent'} ${amount(e.repo.cash)} until ${day(e.repo.end)} against ${shares(e.repo.qty)} ${e.repo.symbol}`;
    case 'repo_closed': return `Repo #${e.repo} ended: ${signed(e.cash)}, including ${signed(e.interest)} interest`;
  }
}

async function showDetails(id) {
  const order = await api('GET', '/orders/' + id);
  $('details-title').textContent = `Order #${id}: ${order.side} ${order.symbol}`;
  $('history').replaceChildren(...order.history.map((h) =>
    el('li', '', describe(h), el('span', 'quiet', '  ' + new Date(h.at).toLocaleTimeString()))));
  $('details-message').textContent = '';
  // How well it went: the price it got against the price when it was placed.
  const { slippage } = order;
  const verdict = !slippage ? '' : trend(slippage) === 'up' ? `${amount(slippage)} worse than` : trend(slippage) === 'down' ? `${amount(slippage.slice(1))} better than` : 'exactly';
  $('quality').hidden = !verdict || order.type === 'exit';
  $('quality').textContent = `Average price ${price(order.symbol, order.avg_price, 2)}. That is ${verdict} the price when it was placed, ${price(order.symbol, order.arrival_price)}, for all that was filled.`;
  const amend = $('amend');
  amend.hidden = !isOpen(order);
  amend.qty.value = order.qty;
  // Only prices that can still be changed are shown.
  for (const [name, usable] of [['limit_price', order.limit_price], ['stop_price', order.stop_price && !order.triggered]]) {
    amend[name].value = order[name] || '';
    amend[name].disabled = !usable;
    amend[name].parentElement.hidden = !usable;
  }
  amend.onsubmit = async (event) => {
    event.preventDefault();
    try {
      await api('PATCH', '/orders/' + id, {
        qty: Number(amend.qty.value),
        ...prices(amend),
      });
      await Promise.all([showDetails(id), refresh()]);
    } catch (error) {
      $('details-message').textContent = error.message;
    }
  };
  if (!$('details').open) $('details').showModal();
}

function say(text, className = '') {
  $('message').className = 'wide ' + className;
  $('message').textContent = text;
}

async function act(action) {
  try {
    await action();
  } catch (error) {
    say(error.message, 'down');
  }
  await refresh();
}

// The price fields that apply to this kind of order.
function prices(form) {
  const used = ['limit_price', 'stop_price', 'trail'].filter((name) => form[name] && !form[name].disabled && form[name].value);
  return Object.fromEntries(used.map((name) => [name, form[name].value]));
}

// The exit to place once the order fills, if one was asked for.
function exitOf(form) {
  const wanted = ['target', 'stop', 'trail'].filter((name) => form.type.value !== 'exit' && form['exit_' + name].value);
  return wanted.length ? { exit: Object.fromEntries(wanted.map((name) => [name, form['exit_' + name].value])) } : {};
}

function mannerOf(choice, qty) {
  if (choice === 'hide') return { show_qty: Math.ceil(qty / 10) };
  if (choice === 'wait') return { wait_only: true };
  return choice && { spread_seconds: Number(choice) };
}

function updateTicket() {
  const selling = ticket.side.value === 'sell';
  const stopOnly = [...ticket.type.options].find((option) => option.value === 'stop');
  stopOnly.disabled = !selling;
  if (!selling && ticket.type.value === 'stop') ticket.type.value = 'stop_limit';
  const type = ticket.type.value;
  const exits = type === 'exit';
  const stops = type.startsWith('stop') || exits;
  ticket.limit_price.disabled = type === 'market' || type === 'stop';
  ticket.stop_price.disabled = !stops;
  ticket.trail.disabled = !exits;
  for (const [name, title] of [['limit_price', exits ? 'Take profit at' : 'Limit price'], ['stop_price', exits ? 'Stop loss at' : 'Stop price'], ['trail', 'Trail by']]) {
    const field = ticket[name];
    field.parentElement.hidden = field.disabled;
    field.parentElement.firstChild.data = title;
    field.required = !exits;
    field.placeholder = exits ? 'Optional' : '';
  }
  $('protect').hidden = exits;
  $('others').hidden = !['market', 'limit'].includes(type) || !$('shares').childElementCount;
  const isStock = find(ticket.symbol.value)?.product.type === 'stock';
  for (const option of ticket.time_in_force.options) {
    const waits = ['day', 'gtc'].includes(option.value);
    const atClose = option.value === 'close';
    option.disabled = atClose && !isStock || (type === 'market' ? waits : stops && !waits);
  }
  if (ticket.time_in_force.selectedOptions[0].disabled) ticket.time_in_force.value = stops ? 'gtc' : type === 'limit' ? 'day' : 'ioc';
  const { manner } = ticket;
  manner.disabled = type !== 'limit' || !['day', 'gtc'].includes(ticket.time_in_force.value);
  manner.parentElement.hidden = manner.disabled;
  const instrument = find(ticket.symbol.value);
  const stopHint = exits ? ' Fill in at least one price. It only ever closes a position you have.' : !stops ? '' : selling
    ? ' Sells once the bid falls to the stop price. Use it to limit a loss.'
    : ' Buys once the ask rises to the stop price, and never above the limit.';
  const closeHint = ticket.time_in_force.value === 'close' ? ' Everyone who waits for the end of the day trades together, at one price.' : '';
  $('hint').textContent = (instrument ? explain(instrument, selling) : '') + stopHint + closeHint;
  const submit = ticket.querySelector('.submit');
  submit.textContent = selling ? 'Sell' : 'Buy';
  submit.classList.toggle('selling', selling);
}

// What the order is about, in words. The amounts are estimates; the server works out the exact ones.
function explain(i, selling) {
  const qty = Number(ticket.qty.value) || 0;
  const at = Number((!ticket.limit_price.disabled && ticket.limit_price.value) || (selling ? i.bid : i.ask));
  const value = estimate(at * i.multiplier * qty);
  const units = {
    stock: 'shares', option: 'contracts of 100 shares', bond: 'bonds of 1,000', swap: 'swaps on 100,000', fx: `lots of 1,000 ${i.product.base}`,
    future: `contracts of ${shares(i.multiplier)} times the price`,
  }[kindOf(i)];
  const held = JSON.parse($('positions').dataset.held || '{}')[i.symbol] || 0;
  let text = `${shares(qty)} ${qty === 1 ? units.replace(/^(\w+)s\b/, '$1') : units}, worth about ${value}.`;
  if (kindOf(i) === 'swap') {
    const [fixed, floating] = [i.product.fixed_bps / 100, floatingRate()];
    const night = ((fixed - floating) / 100 / 365) * 100_000 * qty * (selling ? -1 : 1);
    text = `You ${selling ? 'pay' : 'receive'} ${percent(fixed)} fixed and ${selling ? 'receive' : 'pay'} the floating rate, ${percent(floating)} now, on ${shares(qty * 100_000)}. That is about ${profitText(night)} a night. You gain if rates ${selling ? 'rise' : 'fall'}.`;
  }
  if (kindOf(i) === 'bond') text += ` Built-up interest of ${i.accrued} a bond is added.`;
  if (i.product.margin_bps) text += ` Only ${estimate(marginOf(i) * qty)} is set aside as margin.`;
  else if (selling && qty > Math.max(held, 0) && kindOf(i) !== 'bond') text += ' You would be selling short, which needs margin.';
  return text;
}

ticket.oninput = (event) => {
  // Every type starts with its usual time in force, or a limit order after a market order would
  // be canceled instead of waiting.
  if (event.target === ticket.type) {
    ticket.time_in_force.value = { market: 'ioc', limit: 'day', exit: 'gtc' }[ticket.type.value] ?? 'gtc';
  }
  updateTicket();
};
async function placeOrder(order) {
  const placed = await api('POST', '/orders', {
    ...order, account, qty: Number(ticket.qty.value), ...exitOf(ticket),
    ...(!ticket.manner.disabled && mannerOf(ticket.manner.value, Number(ticket.qty.value))),
  });
  const failed = placed.status === 'rejected';
  const status = isWaiting(placed) ? `waiting for ${placed.stop_price}`
    : placed.filled && placed.filled < placed.qty ? `filled ${shares(placed.filled)} of ${shares(placed.qty)}`
    : STATUS[placed.status].toLowerCase();
  say(`Order #${placed.id}: ${status}${placed.reason ? ', ' + placed.reason : ''}`, failed ? 'down' : '');
  return failed;
}

let shareAccounts = [];
function showShares() {
  $('shares').replaceChildren(...shareAccounts.filter((a) => a.id !== account).map((a) => {
    const input = el('input');
    Object.assign(input, { type: 'number', min: 0, step: 1, placeholder: '0' });
    input.dataset.account = a.id;
    return el('label', '', a.name, input);
  }));
  updateTicket();
}

// The quantities that other accounts get, next to the one on the ticket.
const sharesOf = () => $('others').hidden ? [] : [...$('shares').querySelectorAll('input')]
  .filter((input) => Number(input.value) > 0)
  .map((input) => ({ account: Number(input.dataset.account), qty: Number(input.value) }));

async function placeBlock(order) {
  const { exit, spread_seconds, show_qty, wait_only } = { ...exitOf(ticket), ...mannerOf(ticket.manner.disabled ? '' : ticket.manner.value, 1) };
  if (exit || spread_seconds || show_qty || wait_only) throw new Error('A shared order has to trade as fast as possible, without protection.');
  const list = [{ account, qty: Number(ticket.qty.value) }, ...sharesOf()];
  const placed = await api('POST', '/blocks', { ...order, shares: list });
  const sum = (of) => shares(placed.reduce((total, o) => total + of(o), 0));
  say(`Orders #${placed[0].id} to #${placed.at(-1).id}: filled ${sum((o) => o.filled)} of ${sum((o) => o.qty)}, shared by ${placed.length} accounts`);
  for (const input of $('shares').querySelectorAll('input')) input.value = '';
  return false;
}

ticket.onsubmit = async (event) => {
  event.preventDefault();
  const submit = ticket.querySelector('.submit');
  submit.disabled = true;
  try {
    const order = {
      client_order_id: clientOrderId, symbol: ticket.symbol.value, side: ticket.side.value,
      type: ticket.type.value, time_in_force: ticket.time_in_force.value, ...prices(ticket),
    };
    const failed = await (sharesOf().length ? placeBlock(order) : placeOrder(order));
    clientOrderId = crypto.randomUUID();
    for (const name of ['target', 'stop', 'trail']) if (!failed) ticket['exit_' + name].value = '';
  } catch (error) {
    // After a lost connection the id stays the same, so trying again cannot place it twice.
    if (!(error instanceof TypeError)) clientOrderId = crypto.randomUUID();
    say(error.message, 'down');
  }
  submit.disabled = false;
  await refresh();
};
$('accounts').onchange = (event) => {
  if (event.target.value === 'new') {
    event.target.value = account;
    $('new-account-message').textContent = '';
    return $('new-account').showModal();
  }
  account = Number(event.target.value);
  showShares();
  refresh();
};
$('cancel-account').onclick = () => $('new-account').close();
$('open-account').onsubmit = async (event) => {
  event.preventDefault();
  const form = event.target;
  try {
    const opened = await api('POST', '/accounts', {
      name: form.name.value.trim(), deposit: form.deposit.value, limits: { short_selling: form.short_selling.value === 'true', max_daily_loss: form.max_daily_loss.value || null, max_weekly_loss: form.max_weekly_loss.value || null },
    });
    account = opened.id;
    form.reset();
    $('new-account').close();
    await loadAccounts();
    await refresh();
  } catch (error) {
    $('new-account-message').textContent = error.message;
  }
};
$('filter').onchange = refresh;
$('close-details').onclick = () => $('details').close();
const endDays = (days, question) => () => {
  if (confirm(question + ' This expires day orders, settles futures, options, interest and repos, and moves every account ahead. Prices also move overnight.')) act(() => api('POST', '/day/end?days=' + days));
};
$('end-day').onclick = endDays(1, 'End the day?');
$('end-week').onclick = endDays(5, 'Skip five business days?');
let limits = {};
$('loss-limit').onclick = () => {
  $('set-limit').amount.value = limits.max_daily_loss ?? '';
  $('set-limit').week.value = limits.max_weekly_loss ?? '';
  $('set-limit').max_share_pct.value = limits.max_share_pct ?? '';
  const banned = limits.banned ?? [];
  const roots = new Set([...market.instruments.map((i) => i.product.underlying ?? i.symbol), ...banned]);
  $('bans').replaceChildren(...[...roots].map((root) => {
    const box = el('input');
    Object.assign(box, { type: 'checkbox', value: root, checked: banned.includes(root) });
    return el('label', '', box, root);
  }));
  $('limit-message').textContent = '';
  $('limit').showModal();
};
$('close-limit').onclick = () => $('limit').close();
$('set-limit').onsubmit = async (event) => {
  event.preventDefault();
  try {
    const pct = event.target.max_share_pct.value;
    const banned = [...$('bans').querySelectorAll(':checked')].map((box) => box.value);
    await api('POST', `/accounts/${account}/loss-limit`, { amount: event.target.amount.value || null });
    await api('POST', `/accounts/${account}/loss-limit`, { period: 'week', amount: event.target.week.value || null });
    await api('POST', `/accounts/${account}/rules`, { banned, max_share_pct: pct ? Number(pct) : null });
    $('limit').close();
    await refresh();
  } catch (error) {
    $('limit-message').textContent = error.message;
  }
};
$('halt').onclick = () => act(() => $('halt').dataset.halted
  ? api('POST', `/accounts/${account}/resume`)
  : api('POST', `/accounts/${account}/halt`, {}));

function showBot(bot) {
  const status = !bot.running ? 'Stopped.'
    : bot.prices_needed ? `Watching prices. It can trade in ${bot.prices_needed} seconds.`
    : 'Running, and looking for trends.';
  $('bot').textContent = bot.running ? 'Stop bot' : 'Start bot';
  $('bot').dataset.running = bot.running ? 'yes' : '';
  $('bot-status').textContent = status;
  $('bot-account').hidden = !bot.running || bot.account === account;
  $('bot-account').onclick = () => { account = bot.account; $('accounts').value = account; showShares(); refresh(); };
}
$('bot').onclick = () => act(async () => {
  await api('POST', $('bot').dataset.running ? '/bot/stop' : '/bot/start');
  await loadAccounts();
});

async function loadAccounts() {
  const accounts = await api('GET', '/accounts');
  account ??= accounts[0].id;
  shareAccounts = accounts;
  showShares();
  $('accounts').replaceChildren(...accounts.map((a) => new Option(a.name, a.id, false, a.id === account)), new Option('New account…', 'new'));
}

// ---- Repos and risk ----

const repoForm = $('repo-form');
function showRepoHint() {
  const { direction, symbol, qty, days } = Object.fromEntries(new FormData(repoForm));
  const bond = find(symbol);
  const rate = market?.rates.repo.find((r) => String(r.days) === days);
  if (!bond || !rate) return;
  const cash = (bond.bid * 10 + Number(bond.accrued)) * qty * (1 - bond.product.haircut_bps / 10_000);
  const paid = rate.rate + (direction === 'borrow' ? 0.05 : -0.05);
  $('repo-hint').textContent = direction === 'borrow'
    ? `You receive about ${estimate(cash)} and pay about ${paid.toFixed(2)}% a year. The bonds stay yours but cannot be sold until you pay it back. The lender keeps ${bond.product.haircut_bps / 100}% of their value as a safety margin.`
    : `You lend about ${estimate(cash)} and earn about ${paid.toFixed(2)}% a year. The bonds are your security.`;
}
repoForm.oninput = showRepoHint;
repoForm.onsubmit = async (event) => {
  event.preventDefault();
  const { direction, symbol, qty, days } = Object.fromEntries(new FormData(repoForm));
  try {
    await api('POST', '/repos', { account, direction, symbol, qty: Number(qty), days: Number(days) });
  } catch (error) {
    $('repo-hint').textContent = error.message;
    return;
  }
  await refresh();
};

function showRepos(repos) {
  table('repo-list', ['Repo', 'Kind', 'Bond', '#Bonds', '#Cash', '#Rate', '#Interest so far', 'Ends'], repos.map((r) => el('tr', '',
    cell('#' + r.id), cell(r.direction === 'borrow' ? 'Borrowed' : 'Lent'), cell(r.symbol), cell(shares(r.qty), 'n'),
    cell(amount(r.cash), 'n'), cell((r.rate_bps / 100).toFixed(2) + '%', 'n'), cell(amount(r.interest), 'n'), cell(day(r.end)))),
  'No open repos. To borrow, buy some bonds first.');
}

const profitText = (number) => (number > 0 ? '+' : '') + estimate(number);
const profitClass = (number) => (number > 0 ? 'up' : number < 0 ? 'down' : '');
function showRisk(risk) {
  const loss = (number) => (number > 0 ? [estimate(number), 'down'] : ['No loss']);
  show('tomorrow', el('dl', 'totals-row',
    total('19 of 20 days lose less than', ...loss(risk.tomorrow.one_in_20)),
    total('99 of 100 days lose less than', ...loss(risk.tomorrow.one_in_100)),
    total('Average of the worst 5 in 100 days', ...loss(risk.tomorrow.bad_day_average))));
  table('exposures', ['Stock', '#Moves like', '#Worth', '#If it rises 1%', '#Each day', '#Per volatility point', ''], risk.exposures.map((x) => {
    const hedge = Math.round(x.shares);
    const text = `${hedge > 0 ? 'Sell' : 'Buy'} ${shares(Math.abs(hedge))} to hedge`;
    return el('tr', '', cell(x.symbol), cell(`${Math.round(x.shares).toLocaleString('en-US')} shares`, 'n'), cell(estimate(x.value), 'n'),
      cell(`${x.shares_after_rise > 0 ? '+' : ''}${x.shares_after_rise.toFixed(1)} shares`, 'n'),
      cell(profitText(x.day), 'n ' + profitClass(x.day)), cell(profitText(x.volatility), 'n ' + profitClass(x.volatility)),
      cell(hedge && find(x.symbol) ? button(text, 'small', () => {
        fillTicket(x.symbol, hedge > 0 ? 'sell' : 'buy');
        ticket.type.value = 'market';
        ticket.time_in_force.value = 'ioc';
        ticket.qty.value = Math.abs(hedge);
        updateTicket();
      }) : '', 'n'));
  }), 'You have no shares or options.');
  for (const list of ['sensitivities', 'stresses']) {
    table(list, ['What happens', '#Your profit or loss'], risk[list].map(({ name, profit }) =>
      el('tr', '', cell(name, 'name'), cell(profitText(profit), 'n ' + profitClass(profit)))), '');
  }
}
const scenario = $('scenario');
const shockOf = () => Object.fromEntries([...new FormData(scenario)].map(([name, value]) => [name, Number(value) || 0]));
function sayScenario(text, className = '') {
  $('scenario-result').className = 'note-line ' + className;
  $('scenario-result').textContent = text;
}
scenario.onsubmit = async (event) => {
  event.preventDefault();
  try {
    const { profit } = await api('POST', `/accounts/${account}/scenario`, shockOf());
    sayScenario(`Your positions would change by about ${profitText(profit)}.`, profitClass(profit));
  } catch (error) {
    sayScenario(error.message, 'down');
  }
};
$('shock').onclick = async () => {
  if (!confirm('Really move the market? Prices and rates change for every account, and stop orders and margin calls can follow. Days are left out.')) return;
  try {
    await api('POST', '/market/shock', shockOf());
    sayScenario('The market has moved.');
  } catch (error) {
    sayScenario(error.message, 'down');
  }
  await refresh();
};

splitForm.onsubmit = async (event) => {
  event.preventDefault();
  const [symbol, into] = [splitForm.symbol.value, Number(splitForm.into.value)];
  const say = (text, className = '') => { $('split-message').textContent = text; $('split-message').className = className; };
  if (!confirm(`Split ${symbol} for every account? Each share becomes ${into}, and costs that much less.`)) return;
  try {
    await api('POST', '/market/split', { symbol, into });
    say(`Each ${symbol} share is now ${into} shares.`);
  } catch (error) {
    say(error.message, 'down');
  }
  await refresh();
};

function showActivity(list) {
  const items = list.map((recorded) => el('li', '', describe(recorded), el('span', 'quiet', '  ' + clock(recorded.at))));
  show('activity', el('ol', 'log', ...items));
}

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
};

async function showProfit(days) {
  const picker = $('profit-day');
  const wanted = account;
  const dates = ['', ...days.map((d) => d.date).reverse()];
  if (picker.dataset.dates !== dates.join()) {
    const chosen = dates.includes(picker.value) ? picker.value : '';
    picker.replaceChildren(...dates.map((date) => new Option(date ? day(date) : 'Today so far', date)));
    picker.value = chosen;
    picker.dataset.dates = dates.join();
  }
  const date = picker.value;
  const { total: sum, since, parts } = await api('GET', `/accounts/${wanted}/profit${date ? `?date=${date}` : ''}`);
  if (wanted !== account || date !== picker.value) return;
  const most = Math.max(...parts.map((p) => Math.abs(p.amount)));
  const row = (p) => {
    const [title, about] = CAUSES[p.cause](p);
    const fill = el('i', trend(p.amount));
    fill.style.width = `${(Math.abs(p.amount) / most) * 50}%`;
    return el('tr', '', cell(title), cell(about, 'quiet name'), cell(el('div', 'bar', fill)), cell(signed(p.amount), 'n ' + trend(p.amount)));
  };
  const last = el('tr', '', cell(el('strong', '', 'Together')), cell(''), cell(''), cell(el('strong', '', signed(sum)), 'n ' + trend(sum)));
  table('profit', ['Cause', 'What it includes', '', '#Profit'], parts.length ? [...parts.map(row), last] : [], 'Nothing has changed yet.');
  $('profit-note').textContent = `${since ? `Counted from the evening of ${day(since)}.` : 'Counted from when the account was opened.'} The total is exact. How it is divided between causes is an estimate from pricing models.`;
}
$('profit-day').onchange = () => refresh();

function showPerformance({ days, best, worst, total_return, largest_fall, volatility }) {
  for (const name of ['trades', 'days']) $(name + '-file').href = `/api/accounts/${account}/${name}.csv`;
  const change = (d) => (d ? `${signed(d.change)} (${percentText(d.percent)})` : '–');
  show('performance-totals', el('dl', 'totals-row',
    total('Return so far', percentText(total_return), profitClass(total_return)),
    total('Largest fall', largest_fall.toFixed(2) + '%'),
    total('Yearly volatility', volatility === null ? 'After 5 days' : volatility.toFixed(1) + '%'),
    total('Best day', change(best)), total('Worst day', change(worst))));
  const at = (d) => new Date(d.date + 'T12:00').getTime();
  const short = (x) => new Date(x).toLocaleDateString([], { day: 'numeric', month: 'short' });
  const points = days.map((d) => ({ x: at(d), y: Number(d.equity), text: amount(d.equity).split('.')[0] }));
  const every = Math.ceil(points.length / 8);
  $('equity').hidden = points.length < 2;
  if (points.length > 1) {
    lineChart($('equity'), {
      label: 'Total value at the end of each day', points, xText: (x) => day(new Date(x).toISOString().slice(0, 10)),
      xTicks: () => points.filter((_, i) => (points.length - 1 - i) % every === 0).map((p) => ({ x: p.x, text: short(p.x) })),
      yText: (y) => `${(y / 1000).toLocaleString('en-US', { maximumFractionDigits: 1 })}k`,
    });
  }
  showProfit(days).catch(console.error);
  table('days', ['Day', '#Total value', '#Change', '#Percent'], [...days].reverse().slice(0, 60).map((d) => el('tr', '',
    cell(day(d.date)), cell(amount(d.equity), 'n'), cell(signed(d.change), 'n ' + trend(d.change)), cell(percentText(d.percent), 'n'))),
  'No days have ended yet. Press End day to finish the first one.');
}

// ---- Rebalancing ----

let rebalanceId = crypto.randomUUID();
const targetInputs = () => [...$('targets').querySelectorAll('input')];
const targets = () => Object.fromEntries(targetInputs().filter((input) => input.value !== '').map((input) => [input.name, Number(input.value)]));

async function showRebalance() {
  const stocks = market.instruments.filter((i) => kindOf(i) === 'stock');
  // The fields are made once, because drawing them again would interrupt someone who is typing.
  if (targetInputs().length !== stocks.length) {
    $('targets').replaceChildren(el('table', '', el('thead', '', el('tr', '', el('th', '', 'Symbol'), el('th', 'n', 'Now'), el('th', 'n', 'Wanted'), el('th', 'n', 'What to do'))),
      el('tbody', '', ...stocks.map((i) => {
        const input = Object.assign(el('input'), { type: 'number', name: i.symbol, min: 0, max: 100, step: 1, ariaLabel: `Percent of ${i.symbol}` });
        input.style.width = '80px';
        input.setAttribute('form', 'rebalance-form');
        const row = el('tr', '', cell(i.symbol), cell('', 'n'), cell(input, 'n'), cell('', 'n'));
        row.dataset.symbol = i.symbol;
        row.children[0].title = i.name;
        return row;
      }))));
  }
  const wanted = targets();
  const id = account;
  // Asking about every stock also tells how much of each there is now.
  const all = await api('POST', `/accounts/${id}/rebalance/preview`, { targets: Object.fromEntries(stocks.map((i) => [i.symbol, 0])) });
  let plan = [];
  const sum = Object.values(wanted).reduce((a, b) => a + b, 0);
  let problem = sum > 100 ? `${sum}% is more than there is.` : '';
  try {
    if (Object.keys(wanted).length && !problem) plan = await api('POST', `/accounts/${id}/rebalance/preview`, { targets: wanted });
  } catch (error) {
    problem = error.message;
  }
  if (id !== account) return;
  for (const row of $('targets').querySelectorAll('tbody tr')) {
    const { symbol } = row.dataset;
    const { change, value } = plan.find((c) => c.symbol === symbol) ?? {};
    row.children[1].textContent = all.find((c) => c.symbol === symbol).now_pct.toFixed(1) + '%';
    row.children[3].textContent = change ? `${change > 0 ? 'Buy' : 'Sell'} ${shares(Math.abs(change))} for about ${estimate(Math.abs(value))}` : change === 0 ? 'Nothing' : '–';
    row.children[3].className = `n ${change > 0 ? 'buy' : change < 0 ? 'sell' : 'quiet'}`;
  }
  $('rebalance-rest').textContent = problem || (sum ? `${sum}% in these stocks.` : '');
}
$('targets').oninput = () => { $('rebalance-message').textContent = ''; showRebalance().catch(console.error); };
$('equal-parts').onclick = () => {
  const inputs = targetInputs();
  for (const input of inputs) input.value = Math.floor(100 / inputs.length);
  $('targets').oninput();
};
$('rebalance-form').onsubmit = async (event) => {
  event.preventDefault();
  const message = $('rebalance-message');
  try {
    const orders = await api('POST', `/accounts/${account}/rebalance`, { client_order_id: rebalanceId, targets: targets() });
    const refused = orders.filter((o) => o.status === 'rejected');
    message.className = refused.length ? 'down' : '';
    message.textContent = refused.length ? `${refused[0].symbol}: ${refused[0].reason}` : `Placed ${orders.length === 1 ? 'one order' : `${orders.length} orders`}. They trade as shares come on offer, until the day ends.`;
    rebalanceId = crypto.randomUUID();
  } catch (error) {
    message.className = 'down';
    message.textContent = error.message;
    if (!(error instanceof TypeError)) rebalanceId = crypto.randomUUID();
  }
  await refresh();
};

// ---- Looking back ----

// Moving the slider quickly asks only for where it stops.
let pastTimer;
let pastOf;
async function lookBack(step) {
  const wanted = pastOf = account;
  let past;
  try {
    past = await api('GET', `/accounts/${wanted}/past${step ? `?step=${step}` : ''}`);
  } catch (error) {
    $('past-event').textContent = error.message;
    return;
  }
  const slider = $('past-step');
  if (wanted !== account || (step && step !== Number(slider.value))) return;
  slider.max = past.steps;
  slider.value = past.step;
  $('past-back').disabled = past.step === 1;
  $('past-forward').disabled = past.step === past.steps;
  const { event, at } = past.last;
  const about = event.order ? `Order #${event.order}: ` : '';
  slider.ariaValueText = `${past.step} of ${past.steps}`;
  $('past-event').textContent = `${past.step} of ${past.steps}, ${day(past.date)} at ${clock(at)}. ${about}${describe(past.last)}.`;
  const change = Number(past.cash) - Number(past.cash_before);
  show('past-totals', el('dl', 'totals-row',
    total('Cash', amount(past.cash)),
    total('Cash changed by', change ? signed(change.toFixed(2)) : 'Nothing', trend(change.toFixed(2))),
    total('Realized profit', signed(past.realized), trend(past.realized)), total('Fees paid', amount(past.fees))));
  table('past-positions', ['Symbol', '#Quantity', '#Average price', '#Cost'], past.positions.map((p) => el('tr', '',
    cell(p.symbol), cell(shares(p.qty), 'n'), cell(p.avg_cost ?? '–', 'n'), cell(amount(p.cost), 'n'))), 'Nothing yet.');
  table('past-orders', ['Order', 'Side', 'Symbol', '#Filled'], past.orders.map((o) => el('tr', '',
    cell('#' + o.id), cell(o.side === 'buy' ? 'Buy' : 'Sell', o.side), cell(o.symbol), cell(`${shares(o.filled)} of ${shares(o.qty)}`, 'n'))), 'None.');
}
const goTo = (step) => { $('past-step').value = step; clearTimeout(pastTimer); lookBack(Number($('past-step').value)); };
$('past-back').onclick = () => goTo(Number($('past-step').value) - 1);
$('past-forward').onclick = () => goTo(Number($('past-step').value) + 1);
$('past-step').oninput = () => { clearTimeout(pastTimer); pastTimer = setTimeout(() => lookBack(Number($('past-step').value)), 120); };

const PANELS = [['positions', 'Positions'], ['orders', 'Orders'], ['rebalance', 'Rebalance'], ['repos', 'Repo desk'], ['risk', 'Risk'], ['performance', 'Performance'], ['activity', 'Activity'], ['past', 'Look back']];
function showPanel(id) {
  for (const [name] of PANELS) $(name).hidden = name !== id;
  $('filter').hidden = id !== 'orders';
  if (id === 'past') lookBack();
  refresh();
}
tabs('products', [...PRODUCTS, ['strategy', 'Strategies'], ['pair', 'Pairs']], showProducts);
tabs('panels', PANELS, showPanel);
for (const id of ['underlying', 'expiry']) $(id).onchange = showProducts;

async function refresh() {
  const wanted = account;
  if (wanted === null) return;
  try {
    const panel = $('panels').dataset.value;
    const extra = { repos: ['/repos?account=' + wanted, showRepos], risk: [`/accounts/${wanted}/risk`, showRisk], performance: [`/accounts/${wanted}/performance`, showPerformance], activity: [`/accounts/${wanted}/activity`, showActivity] }[panel];
    const [latest, bot, summary, orders, details] = await Promise.all([
      api('GET', '/market'), api('GET', '/bot'), api('GET', '/accounts/' + wanted),
      api('GET', `/orders?account=${wanted}&open=${$('filter').value}`), extra && api('GET', extra[0]),
    ]);
    if (wanted !== account) return;
    showMarket(latest);
    showBot(bot);
    showAccount(summary);
    showAlerts(summary.alerts, summary.hedges);
    showOrders(orders);
    if (extra) extra[1](details);
    if (panel === 'past' && pastOf !== account) lookBack();
    if (panel === 'rebalance') await showRebalance();
    if (panel === 'repos' && !$('repo-hint').textContent) showRepoHint();
    const symbol = ticket.symbol.value;
    const about = `?account=${wanted}&symbol=${symbol}`;
    const [chart, book] = await Promise.all([api('GET', '/chart' + about), api('GET', '/book' + about)]);
    if (wanted === account && ticket.symbol.value === symbol) {
      showChart(chart);
      showBook(book);
    }
    const reached = alerts.filter((a) => a.reached_at).length;
    document.title = reached ? `(${reached}) Urdu` : 'Urdu';
  } catch (error) {
    document.title = 'Urdu (not connected)';
    $('halted').hidden = false;
    $('halted').textContent = 'Not connected to the server. Trying again.';
    if (!(error instanceof TypeError && /fetch/i.test(error.message))) console.error(error);
  }
}

async function start() {
  await loadAccounts();
  showPanel('positions');
  await refresh();
  setInterval(refresh, 1000);
}
start();
