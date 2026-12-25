// Ramps from 5 to 20 to 50 virtual users. Each run opens its own accounts, so yours is not touched.
//
//   k6 run load/orders.js
//   k6 run -e TARGET=http://localhost:9000 load/orders.js
import http from 'k6/http';
import { check, sleep } from 'k6';

const TARGET = __ENV.TARGET || 'http://localhost:8080';
const ACCOUNTS = 10;
const JSON_BODY = { headers: { 'Content-Type': 'application/json' } };

export const options = {
  stages: [
    { duration: '5s', target: 5 },
    { duration: '10s', target: 20 },
    { duration: '15s', target: 50 },
    { duration: '15s', target: 50 },
    { duration: '5s', target: 0 },
  ],
  thresholds: {
    checks: ['rate>0.999'],
    // Stops early instead of hammering a server that is already struggling.
    http_req_failed: [{ threshold: 'rate<0.01', abortOnFail: true, delayAbortEval: '5s' }],
    http_req_duration: ['p(95)<250'],
  },
};

export function setup() {
  const accounts = [];
  for (let i = 0; i < ACCOUNTS; i++) {
    const body = { name: `Load test ${i + 1}`, deposit: '10000000.00', limits: { max_position: 1000000 } };
    const response = http.post(`${TARGET}/api/accounts`, JSON.stringify(body), JSON_BODY);
    if (response.status !== 201) throw new Error(`could not open an account: ${response.body}`);
    accounts.push(response.json('id'));
  }
  return { accounts, run: Date.now() };
}

export default function ({ accounts, run }) {
  const account = accounts[__VU % accounts.length];
  const id = `${run}-${__VU}-${__ITER}`;
  const place = (order) =>
    http.post(`${TARGET}/api/orders`, JSON.stringify({ account, symbol: 'NOVA', side: 'buy', ...order }), JSON_BODY);

  // Far below the market, so it waits until it is canceled.
  const waiting = place({ client_order_id: `${id}-limit`, type: 'limit', qty: 1, limit_price: '1.00' });
  check(waiting, { 'limit order is working': (r) => r.status === 201 && r.json('status') === 'new' });
  const canceled = http.post(`${TARGET}/api/orders/${waiting.json('id')}/cancel`, null, {
    tags: { name: 'cancel' },
  });
  check(canceled, { 'limit order is canceled': (r) => r.json('status') === 'canceled' });

  // The market may have run out of shares this second, so a cancel is a normal answer too.
  const market = place({ client_order_id: `${id}-market`, type: 'market', qty: 1 });
  check(market, { 'market order is handled': (r) => ['filled', 'canceled'].includes(r.json('status')) });

  const summary = http.get(`${TARGET}/api/accounts/${account}`, { tags: { name: 'account' } });
  check(summary, { 'account is readable': (r) => r.status === 200 });
  sleep(0.2);
}
