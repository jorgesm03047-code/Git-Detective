# Git Detective

Investiga regresiones explorando el historial de repositorios públicos de GitHub. El MVP importa metadatos, guarda una ventana de la rama predeterminada en PostgreSQL y permite buscar commits y examinar sus cambios.

## Inicio local

Requisitos: Rust estable, Node.js 24, PostgreSQL 17 o Docker Compose. Instala las herramientas de compilación:

```sh
rustup target add wasm32-unknown-unknown
cargo install trunk --locked
cargo install worker-build --locked
npm ci
docker compose up -d --wait
```

Compose aplica la migración al inicializar un volumen vacío. Con un servidor PostgreSQL existente, crea la base y ejecuta `psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f migrations/001_initial.sql` una vez.

```sh
(umask 077 && printf 'ACCESS_TOKEN=%s\n' "$(openssl rand -hex 24)" > .dev.vars)
export CLOUDFLARE_HYPERDRIVE_LOCAL_CONNECTION_STRING_DB='postgres://detective:detective-local@127.0.0.1:55432/detective?sslmode=disable'
npm run dev -- --test-scheduled
```

Abre `http://localhost:8787` e introduce el valor local de `ACCESS_TOKEN`. Puedes añadir `GITHUB_TOKEN` en `.dev.vars` para aumentar la cuota de GitHub API. Usa un token de solo lectura y limitado a datos públicos.

Tras importar un repositorio, dispara el evento programado con `curl -fsS http://localhost:8787/__scheduled` y pulsa **Actualizar estado**. La página de diagnóstico `/health` comprueba el Worker y `/ready` comprueba el esquema de PostgreSQL.

## API

Todas las rutas `/api/v1/*` requieren `Authorization: Bearer <ACCESS_TOKEN>`.

| Método y ruta | Resultado |
|---|---|
| `POST /api/v1/repositories` | Registra un repositorio con `{"url":"https://github.com/owner/repo"}`. |
| `GET /api/v1/repositories?page=1` | Enumera hasta 20 repositorios registrados. |
| `GET /api/v1/repositories/{id}` | Devuelve metadatos, estado y conteos del historial importado. |
| `POST /api/v1/repositories/{id}/sync` | Solicita una nueva sincronización. |
| `GET /api/v1/repositories/{id}/commits?page=1&q=texto` | Busca en mensajes, autores y hashes de la ventana importada. |
| `GET /api/v1/repositories/{id}/commits/{sha}?page=1` | Muestra padres, archivos y parches publicados por GitHub. |

## Arquitectura y alcance

- `detective-core` comparte contratos y validación. `detective-edge` conecta el evento HTTP de Workers con el router Axum, sin abrir un servidor TCP de Axum. `detective-web` ejecuta Leptos en el navegador y Wrangler sirve sus recursos estáticos.
- PostgreSQL conserva la ventana actual y el estado de sincronización. Cron reclama un repositorio por ejecución con `SKIP LOCKED`, lease y reintentos acotados. Cada sincronización reemplaza la ventana de manera atómica cuando se obtiene la respuesta de GitHub. El límite se ajusta con `MAX_IMPORT_COMMITS` entre 1 y 100.
- La integración usa GitHub REST. No clona ni ejecuta código importado. Para merges muestra el parche suministrado por GitHub y enumera sus padres. Los parches pueden omitirse para binarios o cambios grandes.
- El espacio usa un token compartido pensado para un solo equipo. Blame, análisis de errores, bisect, informes e identidad por usuario quedan pendientes. La búsqueda cubre la ventana importada.
- El binding `DB` usa Hyperdrive con `tokio-postgres` sobre sockets de Workers. La configuración versionada tiene un ID de marcador para desarrollo local. El despliegue remoto y la provisión de recursos quedan para la siguiente etapa.

## Verificación

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --target wasm32-unknown-unknown -- -D warnings
cargo test --locked --workspace
npm run dry-run
```

La prueba de integración usa un repositorio público real y consume cuota de GitHub. Ejecútala contra una base local de pruebas, sin trabajos pendientes:

```sh
DETECTIVE_ACCESS_TOKEN="$(sed -n 's/^ACCESS_TOKEN=//p' .dev.vars)" python3 scripts/smoke.py
```
