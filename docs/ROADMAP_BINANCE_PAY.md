# Tarea Pendiente: Integración de Pagos con Binance Pay (Agentes `paid`)

## Objetivo
Permitir que los creadores de agentes marcados como `pricing_mode = "paid"` (`price_usd > 0`) puedan cobrar en USDT/USDC mediante **Binance Pay**, desbloqueando el acceso por `(buyer_node_id, agent_id)` en el coordinador.

## Alcance Técnico
1. **Coordinador (`crates/hivebear-coordinator`)**:
   - `POST /payments/binance/create-order`: genera orden en Binance Pay API (firmada con `BINANCE_PAY_API_KEY` + `BINANCE_PAY_SECRET` en variables de entorno, nunca en código) y devuelve `checkoutUrl` + `qrcodeLink`.
   - `POST /payments/binance/webhook`: valida la firma criptográfica del webhook de Binance Pay y, cuando `bizStatus == "PAY_SUCCESS"`, registra la licencia activa `(buyer_node_id, agent_id, expires_ts)` en el ledger persistente.
   - `POST /agents/use`: si `pricing_mode == "paid"`, verificar que exista licencia vigente para `(buyer_node_id, agent_id)` o devolver `402 Payment Required` con `checkoutUrl`.
2. **App Desktop / Android APK (`Chat.tsx`)**:
   - Al seleccionar un agente `paid` sin licencia activa, mostrar botón **"Pagar con Binance Pay (USDT)"** con QR / enlace directo de pago.
3. **Reparto de ingresos**:
   - Registrar el saldo acreditado al `author_node_id` (y su Binance Pay ID / UID para liquidación).
