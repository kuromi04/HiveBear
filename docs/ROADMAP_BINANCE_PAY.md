# Economía Unificada de HiveBear & Integración Binance Pay

Este documento unifica el modelo económico (Karma + Planes + Marketplace de Agentes) y define la integración técnica de **Binance Pay (USDT/USDC)** tanto para la plataforma como para los creadores de agentes.

---

## 1. Los 3 Pilares de la Economía HiveBear

| Pilar | Destinatario del Pago | Moneda | Estado |
| :--- | :--- | :---: | :---: |
| **1. Uso de Red y Agentes por Karma** | Nodo Worker o Creador del Agente | **Karma** (interno) | **Activo (`v0.2.48`)** |
| **2. Compra de Karma y Planes (`Pro Pass` / `Team`)** | **Wallet de Plataforma (`@kuromi04`)** | **USDT / USDC (Binance Pay)** | **En hoja de ruta** |
| **3. Venta / Alquiler de Agentes `paid`** | **Wallet del Creador (85%) + Plataforma (15%)** | **USDT / USDC (Binance Pay)** | **En hoja de ruta** |

---

## 2. Planes Oficiales y Paquetes de Karma (Coherentes con `README.md` y App)

1. **🌱 Community & P2P Miner — `$0 / siempre`**
   - Modelos locales y WiFi LAN gratis (`0 Karma`).
   - Gana `+1 Karma` por cada 10 tokens servidos con tu PC (`WorkReceipt` Ed25519).
   - Sube gratis a `CONTRIBUTOR` (1 Karma) y `VIP_ALPHA` (2,000 Karma).
2. **⚡ Paquetes de Karma (Recarga directa vía Binance Pay)**
   - **Pack Starter**: `500 Karma` — **$2.00 USDT** (ideal para probar agentes `karma` y modelos en la nube).
   - **Pack Power**: `2,500 Karma` — **$8.00 USDT** (desbloquea `VIP_ALPHA` al instante).
3. **👑 Pro Pass — `$9.99 USDT / mes`**
   - Rango `VIP_ALPHA` instantáneo + **`+5,000 Karma/mes`** para usar nodos GPU del Mesh y agentes `karma`.
4. **🛡️ Team / Enterprise Hive — `$19 USDT / asiento / mes`**
   - Coordinador privado, pool de GPUs compartido de empresa y agentes internos privados.

---

## 3. Marketplace de Agentes (Creadores con su propia Wallet)

* **Regla Give-to-Earn (ya activa)**: para publicar un agente `karma` o `paid`, el creador debe tener al menos **1 agente gratuito (`free`)** activo en la biblioteca.
* **Configuración de cobro del creador**:
  * Campo `creator_payout_id` en el perfil del creador / agente (Binance Pay ID o dirección USDT BEP20/TRC20).
* **Reparto transparente en ventas `paid`**:
  * **85% para el creador del agente** (acreditado a su balance de liquidación / Binance Pay).
  * **15% para HiveBear** (mantenimiento del coordinador HTTPS, Relay 4G/5G y descubrimiento global).

---

## 4. Plan de Implementación Técnica (Binance Pay)

1. **Variables seguras en el coordinador** (nunca en el repositorio):
   - `BINANCE_PAY_API_KEY` y `BINANCE_PAY_SECRET` en el servidor de producción (`hivebear-coordinator`).
2. **Endpoints en `crates/hivebear-coordinator`**:
   - `POST /payments/binance/create-order`: crea orden para `buy_karma`, `pro_pass`, `team_hive` o `buy_agent` (`agent_id`) y devuelve `checkoutUrl` + `qrcodeLink`.
   - `POST /payments/binance/webhook`: verifica la firma criptográfica de Binance Pay y, al confirmar `PAY_SUCCESS`:
     - Si es **Karma / Plan**: acredita el Karma y/o activa `VIP_ALPHA` en el ledger persistente.
     - Si es **Agente `paid`**: registra la licencia `(buyer_node_id, agent_id, expires_ts)` y acredita el 85% al saldo de liquidación del `author_node_id`.
   - `POST /agents/use`: para agentes `paid`, valida licencia activa o devuelve `402` con `checkoutUrl`.
3. **Interfaz en App (PC y Android APK)**:
   - En **Account**: botones *"Comprar Karma con Binance Pay"* y *"Activar Pro Pass ($9.99 USDT)"*.
   - En **Modal `+ Agente`**: campo opcional *"Tu Binance Pay ID / Wallet USDT"* al elegir modalidad `De Pago ($)`.
