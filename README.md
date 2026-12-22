# Git Detective

Investiga regresiones explorando el historial de repositorios públicos de GitHub. El MVP importa metadatos, guarda una ventana de la rama predeterminada en PostgreSQL y permite buscar commits, examinar sus cambios y documentar el origen de una regresión.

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

## Bisect automático en local

El proceso local de investigación usa Docker como entorno separado y Wrangler para la aplicación. En macOS puedes usar Colima con `colima start --mount none`. Ten el servidor de Wrangler del apartado anterior en marcha y, en otra terminal:

```sh
docker pull node:24-bookworm-slim
npm run local
```

Abre `http://localhost:8788` y desbloquea el espacio con el mismo token local. En **Investigar una regresión**, introduce una URL pública de GitHub, los hashes completos de un commit bueno y uno malo, y una prueba de shell. Usa **Cargar regresión de ejemplo** para reproducir el caso de casillas de [Marked #4045](https://github.com/markedjs/marked/issues/4045).

- La prueba se ejecuta en la raíz de cada revisión con Node.js 24 y utilidades de shell. Debe devolver `0` si pasa, `1` si reproduce el fallo y `125` si la revisión no se puede probar. Otros códigos se registran como indeterminados.
- El proceso comprueba los extremos y divide el grafo de commits. Cada revisión usa un contenedor nuevo sin red, montajes del host ni acceso al daemon. El límite es 30 segundos por prueba, 20 ejecuciones por investigación y un rango de hasta 255 revisiones con ascendencia completa. La prueba debe funcionar con las dependencias disponibles sin red.
- El resultado incluye las revisiones probadas y su salida, el enlace al commit y el informe Markdown. Descarga el informe para conservarlo después de reiniciar el proceso local. El resultado es ambiguo cuando las pruebas completadas no aíslan un único commit.
- La ejecución automática es local y está separada del Worker. El servidor escucha en loopback y requiere el token local para crear o consultar investigaciones.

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

## Investigar una regresión

Abre un repositorio sincronizado y despliega las herramientas dentro de **Investigación**.

- **Commits sospechosos.** Introduce una ruta relativa exacta, términos del mensaje, o ambos. La señal de archivo vale 65 puntos, la coincidencia de todos los términos vale 20, y la posición en el historial añade hasta 15. La consulta de archivo usa GitHub y se cruza con la ventana importada. La puntuación es una heurística y la ruta no sigue renombramientos.
- **Bisect asistido.** Carga las revisiones, elige un commit bueno y un descendiente malo. La herramienta examina las relaciones de padres, incluye ramas de merge y elige una revisión que divide el conjunto restante. Prueba el commit fuera de Git Detective y marca **Bueno**, **Malo** o **Indeterminado**. Si faltan ancestros en el rango, el inicio se bloquea. Si los resultados indeterminados impiden aislar una revisión, se muestran las posibilidades restantes. El método supone que el fallo persiste en los descendientes del cambio que lo introdujo.
- **Informe.** Añade título, descripción, notas y conclusión. El Markdown incluye candidatos, evidencias, decisiones de bisect y resultado. El expediente y la sesión se guardan por repositorio en el navegador. Descarga el informe para compartirlo o conservarlo fuera del navegador.

Las rutas de investigación requieren el mismo token del espacio.

| Método y ruta | Resultado |
|---|---|
| `POST /api/v1/repositories/{id}/suspects` | Clasifica candidatos con `{"path":"src/lib.rs","terms":"parser"}`. |
| `GET /api/v1/repositories/{id}/snapshot` | Devuelve hasta 100 commits importados con sus relaciones de padres para el bisect. |

## Arquitectura y alcance

- `detective-core` comparte contratos y validación. `detective-edge` conecta el evento HTTP de Workers con el router Axum, sin abrir un servidor TCP de Axum. `detective-web` ejecuta Leptos en el navegador y Wrangler sirve sus recursos estáticos.
- PostgreSQL conserva la ventana actual y el estado de sincronización. Cron reclama un repositorio por ejecución con `SKIP LOCKED`, lease y reintentos acotados. Cada sincronización reemplaza la ventana de manera atómica cuando se obtiene la respuesta de GitHub. El límite se ajusta con `MAX_IMPORT_COMMITS` entre 1 y 100.
- La integración usa GitHub REST. No clona ni ejecuta código importado. Para merges muestra el parche suministrado por GitHub y enumera sus padres. Los parches pueden omitirse para binarios o cambios grandes.
- El espacio usa un token compartido pensado para un solo equipo. Blame, análisis de stack traces, expedientes compartidos e identidad por usuario quedan pendientes. La búsqueda cubre la ventana importada.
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

Para repetir la prueba de bisect automático con el caso de Marked usa `node scripts/smoke-automatic.mjs` mientras la aplicación local escucha en el puerto 8788.
