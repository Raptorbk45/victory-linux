# Por qué los segundos con mucha textura tardan el doble

Solo lectura. Fuentes:
- logs `/tmp/game-run-{stats1,hidden,delay,both}.log`;
- medidor: `old-20261204T202658Z` = corrida hidden (20:22:15–20:25:29), `old-20261204T203217Z` = corrida both (20:28:32–20:29:41);
- código en `.scratch/victory-xmem` (`a057182`).

Etiquetas: **[medido]**, **[leído]**, **[inferido]**.

Método:
- Segundos con 2.000–6.000 draws. **Pesados**: `texture_mb > 10`; **livianos**: `texture_mb < 3`.
  - hidden: 16 pesados y 29 livianos;
  - both: 7 pesados y 8 livianos.
- sched.txt da, por hilo, tiempo en CPU, en cola de CPU y wchan.
- perf da solo espacio de usuario y sin pilas; 499 Hz, ~2 ms por muestra.
- Scripts en `/tmp/opencode/tex/`: `sec.py`, `cmp.py`, `tid.py`, `tidf.py`, `wch.py`, `reg.py`.

## Resumen

1. **El camino crítico es nuestro hilo de envío (`victory-submit`, el lane).**
   - En los segundos pesados su línea de tiempo **cubre el frame entero**: 51 ms de 54,6.
   - El título lo espera en el present: `title_present_ms` 7,8 contra 0,3 ms/frame.
   - El hilo de render del título (`fn_4fb0ad0`) pasa ese tiempo **girando en espera** (`sched_yield`/`getrusage`): no trabaja.
   - La GPU está **ociosa 17 ms/frame** (`busy_percent` 73 contra 98).
2. **Los +25 ms/frame del lane, desglosados [medido, hidden]:**

   | Parte | ms/frame |
   |---|---:|
   | Esperando que la GPU termine vuelos previos (`value_ms`) | **+9,9** |
   | CPU propia | **+6,5** |
   | En cola de CPU, listo pero sin núcleo | **+2,8** |
   | Bloqueado en locks del kernel (`drm_exec_lock_contended`) y fences | **+3,3** |
   | Esperando la traducción de listas (`lists_ms`) | **+2,9** |

3. **El costo "por MB" de las texturas no es lo que alarga el frame.**
   - Toda nuestra CPU de refresco de texturas, sumando todos los hilos, cuesta **~0,8–0,9 ms por MB**. Está **repartida en 12 hilos de ayuda** y en su mayor parte solapada.
   - Sobre el lane cae ~0,1 ms/MB (`texture_ms` 2 ms/frame para 18,6 MB).
   - El coeficiente de ~1,5 ms por MB/frame de la regresión **no es causal**: `texture_mb` marca **ráfagas de streaming**, donde pasan juntas cinco cosas:
     1. el **descomprimido de DirectStorage** ocupa ~1 núcleo más y deja 0,8 s/s en cola de CPU;
     2. el **mover de páginas** sube ~400 páginas/s a VRAM;
     3. se crean texturas de host: la **VRAM crece ~180 MB/s**;
     4. hay más operaciones VA;
     5. **la GPU tarda +11 ms/frame en devolver los vuelos**.
4. **En la corrida both, lo que mejor explica el frame es el tiempo ocupado de la GPU por frame**: r = 0,98 y R² 0,97, con 1,74 ms de frame por ms de GPU. Con eso, `texture_mb` agrega poco (coef 0,33).
   - RGP vio ~2 ms de copias. Ese "ocupado" se mide desde que se envía hasta que termina, así que **incluye lo que el kernel hace esperar a los trabajos**: movimientos de BOs, tablas de páginas, desalojos.
   - **Ese es el hueco principal sin explicar.** Hace falta medirlo (§4.2).
5. **Las lecturas por BAR (VRAM) no explican el costo.**
   - Son 0,7 MB/frame en 1,6 ms/frame de tiempo de hilo, casi todo en los hilos `victory-wide`, y en el lane 0,23 ms/frame.
   - Es caro por MB (~2,3 ms/MB, 3× la RAM), pero es el 4 % de los bytes.
   - `read_through` ya baja de la tarjeta las páginas que leemos.
6. **Primero, tres corridas A/B sin código y dos contadores** (§4):
   - `VICTORY_DSTORAGE_WORKERS=6` (o `VICTORY_DSTORAGE_PRIORITY=-2`);
   - `VICTORY_PAGES=0 VICTORY_SPLIT=0`;
   - `VICTORY_TEXTURE_COSTS=1`;
   - el reparto del trabajo del lane por tipo de trabajo, en VIctory;
   - el tiempo real de cada motor de la GPU (fdinfo), en el medidor.

---

## 1. Camino crítico

### 1.1 Líneas `stats:` por frame (medias)

| Campo | hidden pesado | hidden liviano | both pesado | both liviano |
|---|---:|---:|---:|---:|
| `frame_ms` | 54,6 | 29,2 | 48,8 | 31,0 |
| draws | 3.273 | 3.631 | 3.232 | 2.843 |
| `texture_mb` | 18,6 | 1,6 | 17,5 | 2,0 |
| `sender busy_ms` (lane trabajando) | **30,6** | 19,8 | 27,5 | 17,7 |
| `lane_stood value_ms` | **13,2** | 3,4 | 11,5 | 5,1 |
| `lane_stood lists_ms` | 3,2 | 0,3 | 1,0 | 0,5 |
| `title_present_ms` (el título espera al lane) | **7,8** | 0,3 | 5,3 | 0,5 |
| `preparing_ms` | 11,4 | 4,2 | 9,9 | 4,3 |
| ↳ `copy_ms` | 4,5 | 1,8 | 4,2 | 1,7 |
| ↳ `texture_ms` (refrescos en el lane) | 2,1 | 0,2 | 2,1 | 0,6 |
| `refresh all_ms` (refrescos, **todos los hilos**) | **15,3** | 2,3 | 13,5 | 3,1 |
| `clock idle_ms` (GPU sin trabajo) | **17,2** | 0,6 | 10,3 | 2,1 |
| ↳ `idle_behind_us_ms` | 4,5 | 0,2 | 2,6 | 0,5 |
| GPU ocupada por frame (`busy% × frame`) | **40,2** | 28,7 | 39,4 | 29,3 |
| `bar_kb` / `bar_ms` | 699 / 1,6 | 8 / 0,04 | 174 / 0,3 | 1 / 0,0 |
| traducción de listas, ms/frame sumando hilos | 131 | 72 | 143 | 73 |
| `um flush_ms`, por segundo | 121 | 21 | 49 | 10 |

### 1.2 Hilo por hilo (sched.txt, ms por frame) [medido]

**Lane (`victory-submit`):**

| hidden | pesado | liviano | Δ |
|---|---:|---:|---:|
| en CPU | 12,3 | 5,7 | **+6,6** |
| en cola de CPU | 6,3 | 3,4 | **+2,8** |
| `futex_wait` (esperas del lane: valor, listas, título, ayudantes) | 28,7 | 19,0 | +9,7 |
| `drm_exec_lock_contended` (D y S) | 2,8 | 0,1 | **+2,6** |
| `dma_fence_wait_any_timeout` | 0,7 | 0,1 | +0,6 |
| **suma ≈ frame** | ~51 | ~29 | |

La corrida both da lo mismo: CPU 11,1/5,6, cola 6,4/4,0 y `drm_exec` 2,9/0.

**Render del título (`fn_4fb0ad0`, tid 1212584):**
- En CPU 24,8 contra 16,9 ms/frame, pero perf lo ve en `fn_4fb0ad0` (6,3), `getrusage` (4,2) y `sched_yield` (2,0): **un bucle de espera activa**.
- Más `ntsync_schedule` 20,3 contra 8,0 ms dormido.
- **Espera, no limita.**

**Hilo principal del título (1212559):** +10 ms/frame, sobre todo `ucrtbase` y el decodificador opus (audio). No está en el camino: el título espera en el present.

**`vkd3d_queue`:** `futex_wait` 32,8 contra 8,0 (sin trabajo) y `dma_fence_default_wait` 8,6 contra 13,5. **Tampoco es el cuello.** El vaciado de mapeos corre ahí y, como se vio, sacarlo no cambió el frame.

### 1.3 Toda la máquina [medido, hidden]

| Grupo | CPU pesado | CPU liviano | Cola pesado | Cola liviano |
|---|---:|---:|---:|---:|
| `dstorage` (12 hilos, prioridad −1) | **1.234** | 257 | **1.087** | 267 |
| `victory:disk$` | — | — | 272 | 0 |
| `title-main` (todos) | 3.896 | 4.482 | | |
| `victory-list` (12 hilos) | 1.108 | 1.395 | 1.357 | 1.639 |
| `victory-wide` | 122 | 46 | | |
| `uploads ahead` | 57 | 9 | | |
| **Total** | 7.169 | 6.940 | 6.620 | 5.686 |

Todo en ms/s. La CPU es un Ryzen 5 5600X: 6 núcleos y 12 hilos.

- La máquina **siempre** tiene ~6 s/s de cola: hay sobre-suscripción en ráfagas, con 12 hilos de listas que despiertan juntos.
- En los segundos pesados, el descomprimido de DirectStorage (`zlib_rs::inflate*` +490 ms/s, `bcpack::decode/plain/bc1/bc7` +335 ms/s) **suma ~1 núcleo y ~0,8 s/s de cola**.
- La cola del lane por frame correlaciona r = 0,87 con `frame_ms` (hidden) y 0,89 (both).

### 1.4 Conclusión de 1 [inferido]
- **El lane es el camino crítico y está casi 100 % ocupado** en los segundos pesados.
- El título lo espera en el present, y la GPU lo espera a él (17 ms ociosa) **y él a la GPU** (13 ms en `value_ms`). Es una **serialización**: cada ms de GPU ocupada se paga ~1,7 veces en el frame.
- De los +25 ms:
  - ~10 son la GPU devolviendo tarde los vuelos;
  - ~6,5 son CPU del lane;
  - ~3 son espera de núcleo por la contención con DirectStorage;
  - ~3 son locks del kernel del VM;
  - ~3 son la traducción de listas, que es más lenta porque los hilos de listas también refrescan texturas y compiten por CPU.

## 2. ¿A dónde van los ms por MB de nuestro lado?

Perf, crecimiento pesado − liviano en ms/s (hidden), para lo relacionado con texturas. Base: Δ ≈ 283 MB/s refrescados (340 contra 57 MB/s).

| Función | list | wide | uploads ahead | lane | Σ ms/s | ms/MB |
|---|---:|---:|---:|---:|---:|---:|
| `texture::digest` (hash de 128 bits) | 32,4 | 18,2 | 7,1 | 4,2 | **62** | 0,22 |
| `victory_safe_copy_at` (leer memoria del título, RAM) | 24,8 | 14,1 | 4,5 | 5,7 | **49** | 0,17 |
| Sin símbolo en `victory.exe` (`V:`; probablemente el des-tilado o la copia en asm, sin `.pdata`) | — | 26,4 | 7,1 | 6,4 | **40** | 0,14 |
| `ucrtbase` (memcpy a staging) | 25,0 | 5,9 | 0,7 | — | **32** | 0,11 |
| `heap_textures`, `texture_stamp`, `Layout::tiled/row/column`, `Ranges::take`, `note_buffer`, B-trees | ~45 | ~4 | ~3 | ~1 | **~53** | 0,19 |
| `victory_wc_lines` (lectura por BAR, streaming loads) | 2,7 | 13,3 | — | 4,6 | **21** | 0,07 (≈1,6 ms por MB **leído de VRAM**) |
| Creación de imágenes y vistas de RADV (`radv_image_view_init`, `HwlGetPreferredSurfaceSetting`, `ac_build_texture_descriptor`) | ~1,5 | — | ~2 | ~1 | ~5 | 0,02 |
| **Total** | | | | | **~260** | **~0,9** |

- Coincide con `refresh all_ms`: 15,3 ms/frame para 18,6 MB = 0,82 ms/MB.
- **Del total, en el lane caen ~1,3 ms/frame** (digest, safe_copy, wc_lines y `V:`); el resto va en hilos paralelos.
- El hash más la lectura (`digest` + `safe_copy` + memcpy) se llevan ~50 %. El des-tilado propiamente dicho, ~20 %.
- `zlib_rs`/`bcpack` (+870 ms/s) **no** son refrescos de texturas: son nuestro descomprimido de DirectStorage para el título, en los hilos `dstorage`. Es **el mayor consumo nuevo de CPU** en los segundos pesados.

**Qué falta medir.** Perf es solo usuario y sin pilas; no ve faltas de página, primeros toques de staging ni ioctls.
1. **`VICTORY_TEXTURE_COSTS=1` (ya existe, `texture.rs:752`).**
   - Imprime cada 5 s "texture ledger, refresh stages per frame, all threads" con las etapas preguntas de mapeo / lectura / hash / des-tilado (`ledger.rs:493–509`).
   - Con el build `diagnostics`, además da MB y ms de CPU de las lecturas según dónde está la memoria: no de la tarjeta, compartida, o de la tarjeta (BAR).
   - Avisa "slow texture refresh" si un refresco pasa de 4 ms.
   - **No estaba activo** en ninguna de las cuatro corridas.
2. **El reparto del `busy_ms` del lane por tipo de trabajo**: envíos, `Job::Map`, presents. Hoy es un único número; spec en §4.1.
3. **Qué hace la GPU en su "ocupado"**: fdinfo por motor, más un RGP en un segundo pesado. Spec en §4.2.

## 3. ¿Por qué no se solapa?

- **El refresco de texturas sí se solapa casi todo**: ~13 de 15,3 ms/frame van en `victory-wide`, `victory-list` y `uploads ahead`. **Pero** los hilos `victory-list` también traducen las listas, y el lane las espera: `lists_ms` +2,9.
  - La traducción **cuesta lo mismo por segundo** en pesados y livianos (~2,4 s/s sumando hilos), con un costo por llamada que se duplica por frame.
  - Los hilos de listas corren **menos** (1,1 contra 1,4 s/s) y esperan más en `futex` (+0,5 s/s): compiten con el refresco que hacen ellos mismos y con `dstorage`.
- **Lo que no se solapa está en el lane:**
  1. **Esperar a la GPU (+9,9 ms).** Los `Job::Value` del título piden que un vuelo anterior haya terminado (~22 por frame, igual en pesados y livianos; `UM-FLUSH.md` §2). Si la GPU devuelve cada vuelo más tarde, el lane se para.
     - La GPU "ocupada" sube +11,5 ms/frame en hidden (+17 en stats1, +10 en both).
     - Con RGP mostrando ~2 ms de copias, el resto **no es trabajo de shaders conocido** [inferido]. Candidatos:
       - (a) **movimientos de páginas del mover** (`VICTORY_PAGES`): en 20:22:37–57 subieron 8.030 páginas (~400/s), y en 20:24:28–49 otras 1.728. Cada subida es un `SET_PLACEMENT` más un CS de "kick"; el kernel copia con SDMA y, al ser BOs `VM_ALWAYS_VALID` que comparten la reserva del VM, **los siguientes trabajos del VM esperan esa copia** [leído del diseño; a verificar];
       - (b) actualizaciones de tablas de páginas (con `DELAY` van dentro del CS);
       - (c) **memoria de VRAM nueva**: en las ventanas pesadas la VRAM sube de 2,8 a 7,4 GB en 25 s y de 8,1 a 9,9 GB (de 10,8) en 30 s. Son bloques de 64 MiB para texturas de host (`pool.rs:979–1000`, sin `CREATE_NOT_ZEROED`), con su limpieza y validación;
       - (d) desalojos cerca del tope de VRAM (9,9/10,8 GB en 20:24:45 y después).
  2. **CPU del lane (+6,6 ms):** ~1,3 de texturas; el resto repartido en grabación de RADV para texturas e imágenes nuevas, `bind::apply` (mapeos del título como `Job::Map`), `um_tree_first`, `title_memory_view` y `title_memory_changed`. Ninguna función sola pasa de 0,5 ms/frame.
  3. **Cola de CPU (+2,8 ms):** el lane compite con 12 hilos `dstorage` (prioridad −1, `dstorage.rs:510–551`), 12 `victory-list` y los trabajadores del título en un 6c/12t.
  4. **Locks del kernel (+2,6 ms):** `drm_exec_lock_contended` es la reserva del VM (o de un BO) tomada por otro ioctl: CS y VA en `vkd3d_queue`, creación de BOs `ALWAYS_VALID`, movimientos. El lane hace ioctls (crear recursos, `SET_PLACEMENT`, CS del kick) que chocan con esos.
- **¿Bloquea al título con ntsync?** El título espera **por diseño** en el present (`FRAMES_MOST = 1`, `behind.rs:1130`): eso es `title_present_ms`. No hay otras esperas nuevas del título sobre nosotros (`title_room_ms` 0, `title_drain_ms` 0).
- **¿Lecturas por BAR?** Medidas y menores:
  - 0,7 MB/frame en hidden y 0,17 en both, a 1,6 ms/frame de tiempo de hilo, casi todo en `victory-wide`; en el lane, 0,23 ms/frame.
  - Las texturas que leemos están casi todas en RAM (el pool de 3.977 MB del título; `page residency`: 539 MB de 5.956 MB paginados en la tarjeta).
  - Las que el mover subió se leen una vez por BAR y `read_through` (`residency.rs:500–530`) las baja en la ola siguiente.
  - **Hipótesis "des-tilado por BAR a 100× más lento": descartada como causa principal.** Sí aporta ~2 ms/frame de hilo de ayuda en las ráfagas de hidden.

## 4. Qué hacer

### 4.0 Corridas A/B sin código (mismas escenas: arresto y entrada a Vice City)

| # | Variables | Qué contesta | Qué mirar |
|---|---|---|---|
| A | `VICTORY_DSTORAGE_WORKERS=6` (y, aparte, `=4`) | ¿Cuánto de los pesados es contención de CPU por el descomprimido? | Cola del lane por frame (sched); `dstorage` CPU y cola; `frame_ms` en pesados; que el streaming no se atrase (texturas borrosas más tiempo; línea `textures uploaded ahead`) |
| A' | `VICTORY_DSTORAGE_PRIORITY=-2` | Lo mismo, cediendo núcleo en vez de quitar hilos. Antes, verificar que Wine lo traduce a `nice`: agregar `nice` al medidor (§4.2) | Ídem, más la columna `nice` de los `dstorage` |
| B | `VICTORY_PAGES=0 VICTORY_SPLIT=0` | ¿Los movimientos de páginas inflan la GPU "ocupada" y los locks del kernel? | GPU ocupada por frame; `value_ms`; `drm_exec_lock_contended` del lane; `bar_kb` → 0. Ojo con los livianos: sin el mover, la GPU lee más de RAM |
| C | `VICTORY_TEXTURE_COSTS=1` (build `diagnostics` si se quiere el reparto RAM/BAR) | Reparto exacto por etapa del refresco en todos los hilos | Línea "texture ledger, refresh stages" y avisos "slow texture refresh" |

Se pueden combinar C con A o B. A y B, mejor por separado.

### 4.1 Spec de instrumentación en VIctory: el trabajo del lane por tipo (apagado salvo `VICTORY_QUEUE_STATS`)

Repo `.scratch/victory-xmem`, rama `sync-upstream`, `a057182`. Archivo `crates/victory-gpu/src/queue/behind.rs`.

(1) Buscar:
```rust
static STOOD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
```
Reemplazar por:
```rust
static STOOD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// `VICTORY_QUEUE_STATS`: since the last line, microseconds the lane worked
/// ([`Job::go`]) by what: submissions (alone or joined), the title's mappings
/// (`Job::Map`), presents, and the rest. The sender line's `busy_ms` is their
/// sum; in the seconds of run hidden (2026-12-04) whose texture refreshes read
/// over 10 MB a frame it was 30.6 ms a frame against 19.8, and the lane's time
/// was the frame's.
static WORKED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
```

(2) En `fn go(self, forced: bool)`, buscar:
```rust
    fn go(self, forced: bool) {
        let began = Instant::now();
```
Reemplazar por:
```rust
    fn go(self, forced: bool) {
        let began = Instant::now();
        let kind = match self {
            Job::Run(..) | Job::Joined(..) => 0,
            Job::Map(..) => 1,
            Job::Present(..) => 2,
            _ => 3,
        };
```

(3) Al final de `go`, buscar:
```rust
        crate::port_journal::set_mark(0);
        STATS[BUSY].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
    }
```
Reemplazar por:
```rust
        crate::port_journal::set_mark(0);
        let us = began.elapsed().as_micros() as u64;
        STATS[BUSY].fetch_add(us, Relaxed);
        if crate::queuestats::level() != 0 {
            WORKED[kind].fetch_add(us, Relaxed);
        }
    }
```

(4) En `pub(super) fn line`, buscar:
```rust
        let [fence, value, lists, other]: [f64; 4] =
            std::array::from_fn(|i| STOOD[i].swap(0, Relaxed) as f64 / 1000.0 / frames);
```
Reemplazar por:
```rust
        let [fence, value, lists, other]: [f64; 4] =
            std::array::from_fn(|i| STOOD[i].swap(0, Relaxed) as f64 / 1000.0 / frames);
        let [sent, mapped, presented, rest]: [f64; 4] =
            std::array::from_fn(|i| WORKED[i].swap(0, Relaxed) as f64 / 1000.0 / frames);
```
y en el `tracing::info!` de `"lane_stood"`, buscar:
```rust
            other_ms = crate::two(other),
            top = %top.join("; "),
            "lane_stood"
```
Reemplazar por:
```rust
            other_ms = crate::two(other),
            worked_send_ms = crate::two(sent),
            worked_map_ms = crate::two(mapped),
            worked_present_ms = crate::two(presented),
            worked_other_ms = crate::two(rest),
            top = %top.join("; "),
            "lane_stood"
```

- `top=` queda al final, como antes: `join_stats.py` corta en `top=`.
- Verificación: `./build.sh check` con 0 warnings.
- **Para qué sirve**: si `worked_map_ms` crece en los pesados, los mapeos del título hechos en el lane (`plan_aliases`/`bind::apply` → `alias_map`) son parte de los +6,6 ms. Si es `worked_send_ms` menos `preparing_ms`, es grabación y envío.

### 4.2 Spec para el medidor (fuera del repo: `/tmp/opencode/why/sampler.py`)

Una vez por segundo (en el mismo lugar donde hoy se revisa `comm`, `check_comm`), agregar dos líneas nuevas que `analyze.py` ignora porque no empiezan con `S` ni con `C`:

```python
def drm_fdinfo(pid):
    out = []
    for fd in os.listdir("/proc/%d/fdinfo" % pid):
        try:
            text = open("/proc/%d/fdinfo/%s" % (pid, fd)).read()
        except OSError:
            continue
        if "drm-driver:\tamdgpu" not in text:
            continue
        kv = [l.replace("\t", "").replace(" ", "") for l in text.splitlines()
              if l.startswith(("drm-engine-", "drm-memory-", "amd-evicted-", "amd-memory-", "amd-requested-", "drm-client-id"))]
        out.append(fd + "|" + "|".join(kv))
    return out
```

En el bucle, con `check_comm`:
```python
            for item in drm_fdinfo(PID):
                out.write("G %d %s\n" % (now, item))
            out.write("N %d %s\n" % (now, ";".join(
                "%s:%s" % (tid, pread(th.stat, 512, 0).split(b")")[1].split()[16].decode())
                for tid, th in threads.items())))
```

- `G`: el tiempo **real** de cada motor por cliente DRM (`drm-engine-gfx`, `-compute`, `-dma`: el SDMA hace los movimientos y las limpiezas), más la VRAM, la GTT y los desalojos.
  - Si en los segundos pesados `drm-engine-gfx` crece mucho menos que la "GPU ocupada" de `stats: clock` (+11 ms/frame), el exceso es espera del kernel: movimientos, tablas de páginas, dependencias.
  - Si `drm-engine-dma` y `amd-evicted-*` suben, son movimientos o desalojos.
- `N`: el `nice` de cada hilo (campo 19 de `stat`), para saber si `VICTORY_DSTORAGE_PRIORITY` llega al planificador de Linux.
- Verificar en esta máquina que el fdinfo de amdgpu (kernel 7.3 cachyos) trae `drm-engine-*`; desde 6.x lo trae.

**Además**: una captura RGP **durante un segundo pesado** (al entrar a Vice City), para ver los huecos de la cola y las esperas entre colas del frame.

### 4.3 Arreglos, según lo que den las mediciones

| Si la medición dice… | Arreglo | Dónde | Invariante | Riesgo |
|---|---|---|---|---|
| A baja la cola del lane y el frame | Menos trabajadores de DirectStorage por defecto, o prioridad −2 efectiva; o subir la prioridad del lane | `victory-hle/src/modules/dstorage.rs:510–551` (default de `workers`: p. ej. `logical / 2`) | El streaming del título termina igual, solo más repartido | Texturas que tardan más en llegar; medir el tiempo de pedido a llegada (`textures uploaded ahead … ms from the asking`) |
| B baja la GPU "ocupada" y `drm_exec` | El mover no sube páginas durante ráfagas de streaming (tope de páginas/s), o no sube páginas de pools que leemos para texturas (`OURS` del censo) | `victory-gpu/src/um/residency.rs` (olas del mover) | Una página que la GPU lee por dirección sigue visible: mover solo cambia dónde vive | Más lecturas de la GPU desde RAM en escenas estables |
| `G` muestra `drm-engine-dma` y desalojos con la VRAM al tope | Bajar `VICTORY_TITLE_CARD_MB` o el tope de copias de host para que no se llegue al 92 % de VRAM | `run.conf` / `pool.rs` | — | Más re-subidas de texturas soltadas por espacio |
| C muestra el hash como etapa mayor | Saltear el hash cuando `watch::writes` ya dijo qué bloques cambiaron (hoy se hashea para confirmar) | `texture.rs::refresh_timed` | Una textura escrita se re-sube antes del draw que la lee | Bajo; ver el auditor `AUDIT_FRAMES` |
| `worked_map_ms` grande | Hacer los `Job::Map` fuera del lane cuando no hay envío anterior pendiente en esa cola | `xmem.rs::plan_aliases` + `behind.rs` | Un mapeo pedido por la GPU (`CopyPageMappings`) se aplica antes que los envíos posteriores de esa cola | Medio: orden entre colas |

**Lo que no recomiendo** sin esas mediciones: optimizar el des-tilado o el hash por sí solos. Aun bajando su costo a cero, en el lane solo se ganan ~1,3 ms/frame de los +25.

## Advertencias
- Muestras chicas: both tiene 7 segundos pesados y 8 livianos.
- Los segundos pesados son, además, **otro momento del juego** (transiciones, carga de zonas), con el mismo número de draws pero no la misma escena.
- Perf no tiene pilas ni ve el kernel. `V:` sin símbolo son direcciones de `victory.exe` sin `.pdata`, probablemente rutinas en asm.
- La lectura de `drm_exec_lock_contended` y de los movimientos del mover como causa de la GPU "ocupada" es **inferida**. La confirman o descartan la corrida B y el fdinfo.
