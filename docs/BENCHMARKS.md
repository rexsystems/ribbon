# Benchmarks

Measured on Dec 28, 2026 on one 4 vCPU / 16 GB cloud VM, both panels reading
the same MariaDB 11 database (a copy of a Pterodactyl 1.15.3 install, same
APP_KEY, same API keys).

- **Pterodactyl 1.15.3**: nginx + PHP 8.3 FPM (8 static workers), OPcache on
  with `validate_timestamps=0`, `config:cache` and `route:cache` done, file
  cache. This is a tuned production setup.
- **The Rust panel**: release build, default settings, behind no proxy.
- Rate limits raised on both (`APP_API_*_RATELIMIT`) so the numbers measure the
  work, not the throttle.
- Load: `ab -n 3000 -c 32` with an API key.

| Endpoint | Pterodactyl req/s | Rust panel req/s | Faster |
| --- | ---: | ---: | ---: |
| `GET /api/application/users` | 314 | 3,427 | 10.9x |
| `GET /api/application/nodes?include=allocations,location` | 220 | 1,852 | 8.4x |
| `GET /api/application/nests/1/eggs?include=variables` | 200 | 1,534 | 7.7x |
| `GET /api/client/account` | 401 | 6,522 | 16.3x |
| `GET /api/client?type=admin-all` | 358 | 3,692 | 10.3x |
| `GET /api/client/permissions` | 415 | 5,445 | 13.1x |

Mean latency at 32 concurrent requests drops from 77-160 ms to 5-21 ms.

Memory after the run: **18.6 MB** for the Rust panel (one process) against
**370 MB** for the PHP-FPM pool (Pterodactyl also needs Redis and a queue
worker in production; the Rust panel needs neither).

The node daemon idles at about 16 MB of RAM.
