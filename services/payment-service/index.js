const express = require('express');

const app = express();
app.use(express.json());

const PORT = process.env.PORT || 3001;
const VERSION = process.env.VERSION || 'v1';
const LATENCY_MS = parseInt(process.env.LATENCY_MS || '0', 10);
let failRate = parseFloat(process.env.FAIL_RATE || '0.0');

app.get('/health', (req, res) => {
  res.json({ status: 'ok', version: VERSION });
});

app.post('/pay', async (req, res) => {
  if (LATENCY_MS > 0) {
    await new Promise((resolve) => setTimeout(resolve, LATENCY_MS));
  }

  if (Math.random() < failRate) {
    return res.status(500).json({ status: 'failed', version: VERSION });
  }

  res.status(200).json({ status: 'paid', version: VERSION });
});

app.post('/admin/fail-rate', (req, res) => {
  const newFailRate = req.body ? req.body.failRate : undefined;

  if (typeof newFailRate !== 'number' || newFailRate < 0 || newFailRate > 1) {
    return res.status(400).json({ error: 'failRate must be a number between 0.0 and 1.0' });
  }

  failRate = newFailRate;
  res.json({ status: 'ok', version: VERSION, failRate });
});

app.listen(PORT, () => {
  console.log(`payment-service (${VERSION}) listening on port ${PORT}, failRate=${failRate}, latencyMs=${LATENCY_MS}`);
});
