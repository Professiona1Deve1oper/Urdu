// The monthly report: one page that can be printed.
'use strict';

// More than this would not fit on one page.
const MOST_CAUSES = 9;
const MOST_HOLDINGS = 7;
const asked = new URLSearchParams(location.search);
const account = asked.get('account') || '1';
const monthName = (date) => new Date(date + 'T12:00').toLocaleDateString('en-GB', { month: 'long', year: 'numeric' });
const short = (date) => new Date(date + 'T12:00').toLocaleDateString('en-GB', { day: 'numeric', month: 'short' });
const count = (number, one, many = one + 's') => `${shares(number)} ${number === 1 ? one : many}`;
let shown = null;

async function load(month) {
  try {
    const report = await api('GET', `/accounts/${encodeURIComponent(account)}/report${month ? `?month=${encodeURIComponent(month)}` : ''}`);
    history.replaceState(null, '', `?account=${encodeURIComponent(account)}&month=${report.month.slice(0, 7)}`);
    fill(report);
  } catch (error) {
    $('content').hidden = true;
    $('period').textContent = '';
    $('summary').textContent = month ? error.message : 'No day has ended yet, so there is nothing to report. Press End day on the trading screen first.';
  }
}

// The largest causes, with the small ones added up.
function largest(parts) {
  const sorted = [...parts].sort((a, b) => Math.abs(b.amount) - Math.abs(a.amount));
  if (sorted.length <= MOST_CAUSES) return sorted;
  const small = sorted.splice(MOST_CAUSES - 1);
  const cents = small.reduce((sum, p) => sum + Math.round(p.amount * 100), 0);
  return [...sorted, { cause: 'rest', amount: (cents / 100).toFixed(2) }];
}

function summary({ change, start, end, performance, causes }) {
  if (!trend(change)) return `The account ended where it began, at ${amount(end)}.`;
  const grew = trend(change) === 'up';
  const text = `The account ${grew ? 'grew' : 'shrank'} by ${amount(change.replace('-', ''))} (${percentText(performance.total_return)}), from ${amount(start)} to ${amount(end)}.`;
  const largestOf = (sign) => largest(causes.filter((p) => trend(p.amount) === sign)).find((p) => p.cause !== 'rest');
  const [good, bad] = [largestOf('up'), largestOf('down')];
  const named = (p) => `${CAUSES[p.cause](p)[0]} (${signed(p.amount)})`;
  return [text, good && `What helped most: ${named(good)}.`, bad && `What cost most: ${named(bad)}.`].filter(Boolean).join(' ');
}

function tradesTable(target, title, trades, empty) {
  table(target, [title, 'Held', '#Profit'], trades.map((t) => el('tr', '',
    cell(el('div', '', `${shares(t.qty)} ${t.symbol}`, t.is_short ? el('span', 'quiet', ' sold short') : '')),
    cell(t.opened === t.closed ? short(t.opened) : `${short(t.opened)} – ${short(t.closed)}`, 'quiet'),
    cell(signed(t.profit), 'n ' + trend(t.profit)))), empty);
}

function fill(report) {
  shown = report;
  const { name, month, months, from, to, change, performance, trades, holdings } = report;
  $('month').replaceChildren(...[...months].reverse().map((m) => new Option(monthName(m), m.slice(0, 7))));
  $('month').value = month.slice(0, 7);
  document.title = `${name}, ${monthName(month)}`;
  $('title').textContent = document.title;
  $('period').textContent = `${short(from)} to ${short(to)}, ${count(performance.days.length, 'trading day')}${report.is_complete ? '' : '. The month is not over yet'}`;
  $('summary').textContent = summary(report);
  $('content').hidden = false;

  const move = (d) => el('span', '', signed(d.change), el('small', 'quiet', short(d.date)));
  show('totals', el('dl', 'totals-row',
    total('Change', signed(change), trend(change)),
    total('Best day', move(performance.best)), total('Worst day', move(performance.worst)),
    total('Largest fall', performance.largest_fall.toFixed(2) + '%'),
    total('Interest', signed(report.interest)), total('Dividends', signed(report.dividends)), total('Fees', amount(report.fees))));
  valueChart('equity', performance.days, 160);
  profitTable('profit', largest(report.causes), change);

  const average = [trades.average_win && `a win brought ${amount(trades.average_win)}`, trades.average_loss && `a loss cost ${amount(trades.average_loss.replace('-', ''))}`].filter(Boolean).join(' and ');
  const bought = `Orders filled ${count(trades.fills, 'time')}, for ${amount(trades.traded)} in all.`;
  $('trades').textContent = trades.finished
    ? `${count(trades.finished, 'trade')} finished: ${shares(trades.won)} won and ${shares(trades.lost)} lost, together ${signed(trades.profit)}.${average ? ` On average, ${average}.` : ''} ${bought}`
    : `No position was closed completely. ${bought}`;
  $('best').parentElement.hidden = !trades.finished;
  tradesTable('best', 'Best', trades.best, 'No trade made a profit.');
  tradesTable('worst', 'Worst', trades.worst, 'No trade made a loss.');

  $('held').textContent = `Held on the evening of ${short(to)}`;
  const rows = holdings.slice(0, MOST_HOLDINGS).map((h) => el('tr', '', cell(h.symbol), cell(h.name, 'quiet'),
    cell(shares(h.qty), 'n'), cell(h.price ? amount(h.price) : '–', 'n'), cell(h.value ? amount(h.value) : 'Paid daily', 'n')));
  const more = holdings.length - rows.length;
  if (more > 0) rows.push(el('tr', 'quiet', cell(`and ${more} more`), cell(''), cell(''), cell(''), cell('')));
  table('holdings', ['Symbol', 'Name', '#Quantity', '#Price', '#Value'], rows, 'Nothing, only cash.');
}

$('month').onchange = () => load($('month').value);
$('print').onclick = () => print();
addEventListener('resize', () => shown && valueChart('equity', shown.performance.days, 160));
load(asked.get('month'));
