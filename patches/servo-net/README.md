# servo-net 0.9.0 – úprava pro Ferrox

Kopie crate `servo-net` 0.9.0 z crates.io (MPL-2.0) bez testů. Změny jsou v kódu označené „(Ferrox)“:

- `disk_cache.rs` – přepsaná disková mezipaměť (průběžné ukládání, mazání nejdéle nepoužitých souborů)
- `dns.rs` – nová krátká mezipaměť adres serverů
- `connector.rs` – `TCP_NODELAY`, souběžné IPv4/IPv6, spojení dopředu (`preconnect`), pamatování ověřených certifikátů
- `http_cache.rs`, `http_loader.rs`, `resource_thread.rs`, `async_runtime.rs`, `lib.rs` – napojení

Při přechodu na novější Servo: zkopírovat novou verzi, změny přenést a zvýšit `FORMAT` v `disk_cache.rs`.
