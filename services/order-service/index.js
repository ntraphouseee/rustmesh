const express = require('express');
const { randomUUID } = require('crypto');

const app = express();
app.use(express.json());

const PORT = process.env.PORT || 3000;
const PAYMENT_SIDECAR_URL = process.env.PAYMENT_SIDECAR_URL || 'http://payment-sidecar:8081/pay';

app.get('/health', (req, res) => {
  res.json({ status: 'ok', service: 'order-service' });
});

app.post('/checkout', async (req, res) => {
  const requestId = req.headers['x-request-id'] || randomUUID();
  const orderId = req.body.orderId || randomUUID();
  const amount = req.body.amount || 0;

  try {
    const upstreamResponse = await fetch(PAYMENT_SIDECAR_URL, {
      method: 'POST',
      headers: {
        'content-type': 'application/json',
        'x-request-id': requestId,
      },
      body: JSON.stringify({ orderId, amount }),
    });

    const paymentResult = await upstreamResponse.json().catch(() => ({}));

    res.status(upstreamResponse.status).json({
      order: { orderId, amount },
      payment: paymentResult,
      paymentVersion: paymentResult.version || null,
      requestId,
    });
  } catch (err) {
    res.status(502).json({
      error: 'payment_unreachable',
      message: err.message,
      requestId,
    });
  }
});

app.listen(PORT, () => {
  console.log(`order-service listening on port ${PORT}, payment sidecar at ${PAYMENT_SIDECAR_URL}`);
});
