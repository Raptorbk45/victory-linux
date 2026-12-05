# Qué hace por dentro una llamada de lista de 22–127 ms en un traductor (`victory-list-*`)

Fuentes: la corrida del 4/12 a las 21:42 UTC.
- `/tmp/opencode/why/perf.data` y `sched.txt`.
- `/tmp/game-run-tl.log`.
- `tl/tl.105.*` y `tl/tl.110.*`, más las capturas fluidas para comparar.

Los scripts están en `/tmp/opencode/vw/` (`calls.py`, `perfload.py`, `symb.py`, `prof.py`, `acct.py`). No edité repos ni compilé.

Convención: **[M]** es medido; **[I]** es inferido.

## 0. Respuesta corta

**[M]** La llamada larga es el `bind()` del primer draw o dispatch de cada frame. Ese `bind` corre la **pasada de texturas por índice del frame**: `draw.rs:2316`, que llama a `heap_textures` (`draw.rs:3989`). A veces se le suma la pasada de bakes de `early_textures` (`draw.rs:3861`).

Lo dicen los contadores diag que ya estaban en el log (`thin sub …`, `draw.rs:30-180`), promediados por segundo:

| Fase | Lentos (15 s, <20 fps) | Fluidos (170 s) |
|---|---|---|
| `bind: first-draw-of-frame heap_textures` | **1 llamada/frame, 40,8 ms por llamada** (24–91 ms; 39,7 ms/frame) | 1 llamada/frame, **4,6 ms** por llamada (máx. 33,5) |
| `early_textures: bake heap_textures pass` | 0,27/frame, 33,8 ms por llamada (máx. 77) | 0,01/frame, 17,6 ms |

La duración coincide con la de las llamadas largas del timeline (22–127 ms) y aparece una vez por frame. Que cada llamada larga concreta sea esa pasada es **[I]**: el JSON no trae la pila de cada span (ver §5).

**[M] De qué está hecha** (perf de usuario y JSON del timeline), sobre las 18 llamadas ≥20 ms de los segundos lentos (992 ms):

| Componente | ms | % |
|---|---:|---:|
| CPU de usuario (perf) | 507 | 51 |
| Esperas de lock registradas | 179 | 18 |
| Llamadas al kernel registradas (`VirtualProtect`/`Free`/`Alloc`) | 20 | 2 |
| Resto (runqueue, CPU de kernel, sueños sin registrar) | 287 | 29 |

La CPU de usuario es casi toda trabajo de texturas:

| Trabajo | ms |
|---|---:|
| Funciones de texturas con nombre (digest, pasada heap/slots, `inplace::texture_stamp`, pool/staging, detile) | 178 |
| Copias de memoria del título (`safecopy`) | ~72 |
| `memset` de ucrtbase | ~58 |
| Mapas BTree/Hash | ~50 |
| Descriptores de `HostHeap` (casi todo bookkeeping de slots de texturas) | 28 |
| RADV creando imágenes y descriptores de vistas | 28 |

**Pipelines: 0 muestras.**

## 1. Verificaciones previas

**Exe y PDB [M].**
- La advertencia de que `/tmp/opencode/why/bin` tenía el exe RELEASE **no se cumple en esta corrida**:
  - `bin/victory.exe` tiene el mismo md5 que `target/…/diag/victory.exe` (`affb5eba…`). El release es otro (`e23be3c9…`).
  - El PE dice TimeDateStamp 2026-12-04 21:35:51 UTC (18:35:51 local), igual que la fecha del exe diag.
  - El GUID del PDB es `{47408885-FFEF-D404-4C4C-44205044422E}` age 1, igual en el exe (debug directory) y en el `.pdb`.
  - En `maps-20261204T214220Z.txt` el mapeado es `/mnt/fast/victorylinux/…/diag/victory.exe` en `0x140000000`. `/home/emilianolx/victorylinux` es un enlace a `/mnt/fast/victorylinux`.
- Por lo tanto, la simbolización de `RESULT.md` y la de este documento son válidas.
- Para simbolizar usé `llvm-symbolizer --obj=…/diag/victory.exe --inlining`: dirección = `0x140000000` + RVA, porque la imagen no se reubica.

**Configuración de perf [M]** (`perf report --header-only`):
- Evento `cpu-clock:u`: `exclude_kernel=1`, **no hay muestras de kernel**. `kernel.perf_event_paranoid=2`.
- `sample_type = IP|TID|TIME|PERIOD`: **sin call-graph**. Solo la instrucción que se ejecutaba, con sus marcos inline (vía PDB).
- 499 Hz, es decir 1 muestra cada 2,004 ms de CPU de usuario. Reloj `realtime`.

**Ancla temporal [M].**
- En `lane.tsv` el origen es `trace.frames.first()` (`timeline/report.rs`, `lane_tsv`).
- En el JSON el origen es el primer evento (`chrome`, `start = trace.events.first().t0`). Por eso uso como ancla el primer `"a frame ends"` del JSON.
- La hora UTC sale de la línea `"the timeline begins"`. En `record.rs` se registra en el mismo present, justo antes de `begin()` y `frame()`.
- **Validación:** corrí la ventana de cada llamada ≥20 ms ±2/5/10/20 ms.
  - Las muestras del hilo dentro de la ventana tienen el máximo en desfase 0 (253 muestras, contra 223–244 con ±2–5 ms).
  - Hay 0–2 muestras en los 20 ms anteriores y posteriores.
  - Los bordes están alineados a mejor que ~2 ms.

**Emparejar tids [M].**
- Wine pone el comm de Linux a partir de la descripción del hilo. En `sched.txt` (líneas C), `victory-list-0…11` son los tids 1284630…1284641, cada nombre una sola vez.
- El JSON trae los mismos nombres con tid de Windows (por ejemplo `victory-list-9` = 752).
- El emparejamiento por nombre queda confirmado por los bordes nítidos de la validación anterior.

## 2. Las llamadas ≥20 ms de los segundos lentos

| Captura | Hilo | Inicio (ms) | Dura | Usuario (perf, ±1σ) | de ello: texturas / copias | Esperas registradas | Kernel registrado | Resto | Esperas principales |
|---|---|---:|---:|---:|---|---:|---:|---:|---|
| 105 | list-5 | 252,3 | 21,8 | 20±6 | 10 / 6 | 0,0 | 0,1 | 1,6 | — |
| 105 | list-6 | 297,3 | 87,7 | 40±9 | 12 / 12 | 16,1 | 0,8 | 30,7 | guards de watch 14,1 |
| 105 | list-10 | 309,7 | 36,3 | **0** | — | 0,0 | 0 | **36,3** | ninguna registrada |
| 105 | list-5 | 310,1 | 36,0 | 0 | — | 35,8 | 0 | 0,2 | objeto `0x200df80b00` |
| 105 | list-11 | 311,3 | 35,0 | 0 | — | 34,9 | 0 | 0,1 | objeto `0x200df80b00` |
| 105 | list-9 | 366,2 | 23,6 | 12±5 | 2 / 4 | 10,2 | 0,8 | 0,6 | STAGING 4,7; guards 3,8 |
| 105 | list-1 | 465,5 | 55,4 | 34±8 | 8 / 10 | 4,9 | 8,0 | 8,4 | `VirtualFree` 6,7 (99 llamadas) |
| 105 | list-10 | 539,4 | 118,7 | 64±11 | 22 / 14 | 14,1 | 0,1 | 40,5 | STAGING 7,3 |
| 105 | list-1 | 582,8 | 75,4 | 48±10 | 18 / 6 | 3,3 | 3,7 | 20,2 | |
| 110 | list-5 | 28,9 | 43,0 | 30±8 | 10 / 12 | 0,9 | 1,4 | 10,6 | |
| 110 | **list-9** | 147,0 | 55,5 | 42±9 | 22 / 8 | 7,2 | 0 | 6,2 | guards 6,4 |
| 110 | **list-10** | 226,3 | 74,7 | 50±10 | 16 / 10 | 9,6 | 0 | 14,9 | guards 3,6; objeto `0x200d621bd8` 3,6 |
| 110 | list-4 | 288,0 | 127,3 | 38±9 | 12 / 12 | 8,4 | 0,2 | **80,7** | `resource::textures` 4,1 |
| 110 | list-10 | 459,8 | 31,8 | 24±7 | 8 / 6 | 1,8 | 3,4 | 2,6 | |
| 110 | list-0 | 500,0 | 51,0 | 12±5 | 2 / 4 | 21,8 | 0,1 | 17,1 | guards 20,1 |
| 110 | list-0 | 600,9 | 33,0 | 26±7 | 6 / 8 | 2,8 | 0 | 4,1 | |
| 110 | list-5 | 632,6 | 24,6 | 16±6 | 10 / 4 | 6,6 | 1,1 | 0,9 | `inplace::VIEWS` 5,0 |

Las que liberaron las paradas de `RESULT.md` son list-5 @252,3, list-6 @297,3, list-9 @147,0 y list-10 @226,3. Las cuatro son mayormente CPU de usuario en texturas y copias; list-6 suma 16 ms de locks y 31 ms de resto.

**Cómo identifiqué los locks [M].** Simbolicé el sitio de la espera (campo `at` del JSON):
- `0x140f57ad0`: `watch::guards_shared` (`watch.rs:2036`, `RwLock::read`).
- `0x1428dba98`: `inplace::views` (`inplace.rs:251`, vía `texture_stamp`/`follow_texture`). Coincide con el símbolo `inplace::VIEWS` del PDB.
- `0x1410a2ee8`: `texture::STAGING` (`unstage` `texture.rs:2115`, `is_staged` `:2338`).
- `0x1427700e8`: `resource::textures` (`resource.rs:1477`, desde `hand_out_resource`).
- `0x200df80b00` y `0x200d621bd8` son objetos en el heap. Sus sitios solo muestran marcos de std (pila de 14 marcos agotada), así que **el dueño no se identifica**.

**[M] Para `sched.txt`:** "Resto" puede ser runqueue, CPU de kernel o un sueño en una espera no envuelta. En `sched.txt`, la CPU total del hilo (ventana de 100–200 ms que contiene la llamada) menos la CPU de usuario de perf:

| Llamada | Fuera de usuario | Margen |
|---|---:|---:|
| list-4 @288 | ≈67 ms | ±9 |
| list-6 @297 | ≈20 ms | ±7 |
| list-10 @539 | ≈13 ms | ±11 |
| El resto | ruido (|x| ≤ 5) | |

En las ventanas que contienen las llamadas lentas, la runqueue fue de 1–26 ms por hilo.

**[M] La cadena de `0x200df80b00` (tl.105, 309,7 → 346,0 ms).**
- Quedaron esperando sobre ese objeto list-5, list-11, `victory-records-2`, `victory-heap-sync` y el lane (`victory-submit`, 28,5 ms). Se despertaron en cadena, y al primero lo despertó list-10.
- list-10 tuvo ese lock 36 ms con **0 muestras de usuario**, 7,4 ms de CPU en la ventana de 100 ms de `sched` y ninguna espera registrada.
- **[I]** Durmió con el lock tomado dentro de algo que el timeline no envuelve: vkd3d (`d3d12core.dll`), winevulkan o RADV, o el kernel (un fallo de página bloqueado, `mmap_lock`). No se puede distinguir con estos datos.

## 3. Perfil por grupo de llamadas (muestras de usuario, `prof.py`)

| Grupo | Lento ≥20 ms (18 llamadas, 253 muestras) | Fluido ≥20 ms (29, 147) | Fluido <2 ms (27.239, 1.040) |
|---|---:|---:|---:|
| Copia de memoria del título (`victory_safe_copy`, `victory_wc_lines`) | 14,2 % | 6,1 % | 0,7 % |
| memcpy/CRT (`ucrtbase`: 29 de 30 son `memset`; más libc) | 13,8 % | 19,0 % | 7,3 % |
| Texturas: pool/staging (`pool::Ranges::take`, `texture_with_growth`, `staging`) | 10,7 % | 6,8 % | 2,6 % |
| Texturas: `texture::digest` | 10,3 % | 17,0 % | 0,4 % |
| Mapas BTree/Hash (sin llamador) | 9,9 % | 7,5 % | 9,6 % |
| Texturas: pasada heap (`heap_textures`, `HostHeap::texture_slots_*`, `lease_texture`) | 7,9 % | 5,4 % | 1,6 % |
| malloc (mimalloc) | 6,3 % | 4,1 % | 8,4 % |
| RADV (`radv_image_create`, `…_layout`, `image_view_make_descriptor`, addrlib) | 5,5 % | 4,8 % | 23,3 % |
| Descriptores (`HostHeap`: `show_later`, `note_buffer`, `first_viewed`, `index_waiting`) | 5,5 % | 10,2 % | 3,3 % |
| Texturas: `inplace::texture_stamp`/`follow_texture` | 4,7 % | 2,0 % | 1,4 % |
| vkd3d-proton (sin símbolos) | 2,8 % | 2,0 % | 8,1 % |
| Memoria del título (`watch`/`um`/`residency`) | 2,0 % | 3,4 % | 1,8 % |
| Texturas: detile (`Layout::tiled`) | 1,6 % | 4,1 % | 0,1 % |
| Locks girando en usuario | 0,4 % | 2,7 % | 1,7 % |
| Pipelines | **0** | **0** | 1,9 % |
| Traducción común (`State::bind`/`scan`/`batched`, `execute_indirect`…) | ~0 | ~1 | ~12 |

**[M] Comparación.** Las llamadas largas de los fluidos tienen la misma composición que las de los lentos: texturas, copias y `memset`. Las cortas son otra cosa: traducción normal más RADV/vkd3d (`bind`/`scan`, vistas). En los lentos no aparece un trabajo distinto. Aparece **el mismo trabajo, más largo y más seguido**:
- la pasada del primer bind pasa de 4,6 a 40,8 ms por llamada;
- en `picked_textures` (log, ventana 21:44:01→06): `looks_same` pasa de 80 a 485 y `written_uploaded_again` de 8 a 187;
- `texture_mb` por frame es de 20–42 en los segundos lentos, contra 3–5 en los fluidos.

**Por sitio de la llamada** (agregado del `.txt` de cada captura, que usa las pilas; por llamada individual no se sabe) [M]:

| Sitio | Lentos | Fluidos |
|---|---|---|
| `dispatch` | 630 ms en 177 llamadas ≥50 µs, **3,56 ms de media** | 0,71 ms |
| `execute_indirect` | 381 ms en 455, **0,84 ms** | 0,52 ms |

Lo mismo dicen los contadores por fase, en ms/frame:

| Fase | Lentos | Fluidos | Diferencia |
|---|---:|---:|---:|
| `dispatch: bind + planes_due` | 56,7 | 15,3 | +41,4 |
| `indirect: prepare/bind` | 53,7 | 25,1 | +28,5 |

**[I]** El primer bind del frame cae casi siempre en un `dispatch`: el exceso de +41,4 ms/frame ≈ 39,7 ms/frame de `first-draw heap_textures`.

## 4. Hipótesis

**H1. Pasadas de texturas dentro del bind** (`heap_textures` por índice con topes de 250 ms/192 MB, `early_textures`/bakes, `digest`, detile, staging): **CONFIRMADA**.
- **[M] Contadores:**
  - `first-draw-of-frame heap_textures`: 40,8 ms por llamada en lentos contra 4,6 en fluidos, una por frame;
  - la pasada de bakes: 33,8 ms × 0,27 por frame = 8,65 ms/frame.
  - Los topes del código permiten pasadas de hasta 250 ms (750 con backlog ≥1024 slots) y 192 MB por frame (×3) (`draw.rs:4114-4138`).
- **[M] perf, sobre 507 ms de usuario en las llamadas ≥20 ms:**

  | Trabajo | Muestras | ms |
  |---|---:|---:|
  | `digest` | 26 | 52 |
  | pool/staging | 27 | 54 |
  | pasada heap/slots | 20 | 40 |
  | `inplace::texture_stamp` | 12 | 24 |
  | detile | 4 | 8 |
  | **Texturas con nombre** | | **178 (35 %)** |
  | Copias del título (`safecopy`/`wc`) | 36 | 72 |
  | `memset` | 29 | 58 |

  Para las copias y el `memset`, **[I]** casi seguro son lecturas y ceros de texturas (ceros en reservas grandes con `mi_malloc_zero`). Sin call-graph no se pueden atribuir. Con ellas, el techo es ~308 ms (61 %).
- **[M] Lo que no apareció:** `early_textures`, `bake` y `refresh`/`Staging::refresh` no aparecen como nombre en ninguna muestra. Pueden estar inline, pero no hay evidencia directa de `texture::refresh`. El span `"a texture's refresh"` (`texture.rs:1834`) no aparece en los hilos traductores.

**H2. Creación de pipelines, vistas o descriptores: pipelines DESCARTADA; vistas y descriptores, menor.**
- **[M]** 0 muestras en código de pipelines y 0 en el compilador de RADV (nir/aco) dentro de llamadas largas.
- RADV: 14 muestras (~28 ms), todas de **creación de imágenes y vistas**: `radv_image_create`, `radv_image_create_layout`, `ac_compute_surface`, `Addr::V2::Gfx11Lib::…`, `radv_image_view_make_descriptor`, `ac_build_texture_descriptor`, `radv_DestroyImage`, `vkBindImageMemory2`. **[I]** Son las texturas host que crea la pasada.
- vkd3d: 7 muestras (~14 ms, sin símbolos: el DLL no tiene DWARF).
- `descriptor::host` no ligado a texturas: ~28 ms.
- En total ~10–14 % del tiempo de usuario.

**H3. Fallos de página en memoria del título** (lazy/xmem, `ntsync`, `mmap`/`mprotect`): **no se puede confirmar ni descartar del todo**.
- **[M]** Lo que se ve en contra:
  - en usuario, `watch`/`um`/`residency` son 5 muestras (~10 ms);
  - ningún span `"a fault looked at"` en los hilos traductores durante estas llamadas (ni en toda la captura);
  - el wchan de los traductores en `sched.txt` es `futex_wait` o `R`, nunca `ntsync`;
  - las llamadas al kernel registradas suman 20 ms (2 %): `VirtualFree` 6,7 ms en 99 llamadas dentro de list-1 @465, `VirtualProtect` el resto.
- **[M]** Lo que queda abierto: la CPU de kernel no se muestrea. La estimación con `sched` da ~67 ms en list-4 y ~20 ms en list-6 que no son de usuario, aparte de la runqueue. Puede ser fallos de página (memoria del título, o páginas nuevas que pone a cero el kernel), `mmap`/`munmap` u otra cosa.

**H4. Locks: CONFIRMADA como parte (18 %), no como causa principal.**
- **[M]** 179 ms de esperas registradas en las 18 llamadas:

  | Lock | ms |
  |---|---:|
  | objeto `0x200df80b00` (2 traductores esperando a list-10, que durmió 36 ms con él) | 70,7 |
  | `watch::guards_shared` RwLock | 50,5 |
  | `inplace::VIEWS` RwLock | 16,8 |
  | `texture::STAGING` | 16,5 |
  | objeto `0x200d621bd8` (traductores, `victory-records-*` y `heap-sync`) | 11,9 |
  | `resource::textures` | 4,1 |
  | otros | ~8 |

- Locks girando en usuario: ~0,4 %.
- En las cuatro llamadas que trabaron paradas, los locks fueron 0–16 ms de 22–88.

## 5. Lo que los datos actuales no alcanzan a responder

1. **[M] Qué llamada larga concreta es cuál** (`dispatch` o `execute_indirect`, primer bind o bake). Cada span `"a long list call"` guarda su pila (`record.rs`, `called()` → `stack()`), pero `chrome()` (`report.rs`, brazo `_ =>`) no la escribe.
2. **[M] Las fases de la pasada** (mirar, `fingerprint`, bytes mapeados, crear vista, comparar, copiar, staging) por llamada. Sin call-graph no se reparten las copias, el `memset`, los mapas ni el malloc.
3. **[M] El 29 % de "resto"** dentro de las llamadas: CPU de kernel (perf `:u`, `paranoid=2`) y sueños sin registrar (list-10, 36 ms con un lock tomado).
4. **[M] Qué objeto es `0x200df80b00`** y qué hacía su dueño.

### Spec mínimo, apagado por defecto

**A. Sin código (próxima corrida).**
- Agregar **`VICTORY_ROOM_TIMING=1`**. Ya existe (`texture/action_memory.rs:73-156`) y estaba apagado. Por cada pasada de `heap_textures` escribe en el log `index pass duration`:
  - `us` de pared y `active_us` (CPU del hilo, usuario+kernel, en diag vía `GetThreadTimes`);
  - `due` y `refused`;
  - `phase_us`/`calls` de las 9 fases: 0 cola, 1 `fingerprint`, 2 bytes mapeados, 3 resolver/crear vista, 4 comparar origen, 5 lanzar copia, 6 staging de lectura, 7 actualizar slot, 8 revisar respaldo.
- Eso responde el punto 2 por pasada, con hora del log para alinearlo con el timeline.

**B. `timeline/report.rs`, `chrome()`, brazo `_ =>` (~línea 922).** Si `e.stack != 0`, agregar a `args` `"at": names.site(&stacks[e.stack-1])`, igual que el brazo `Kind::Wait`. Así cada `"a long list call"` del JSON dice si es `dispatch`, `execute_indirect` o `draw`.

**C. `timeline/record.rs:81`.** `DEPTH: usize = 14` → `32`. Las esperas en locks del heap solo dejaron marcos de std/hooks. Con más profundidad aparece el sitio de victory (quién espera qué objeto). Cuesta 18 × 8 B más por pila; son 64 Ki pilas, ~9 MB.

**D. Spans diag en `draw.rs`** (cuestan un load cuando el timeline está apagado):
- Línea 2316, alrededor de `self.heap_textures(list, canon.heap(), canon.host)`:
  ```rust
  let _pass = crate::timeline::span("bind: the frame's texture pass");
  ```
- Línea 3861, en `early_textures`, antes de `self.heap_textures(list, heap, host)`:
  ```rust
  let _bake = crate::timeline::span("early_textures: the bake pass");
  ```
- En `resource.rs`, en la creación de la textura host (`hand_out_resource`, ~3330) y en `pool::texture_with_growth` (~974): span `"a host texture made (vkd3d/RADV)"`. Así un sueño dentro de vkd3d o RADV queda como span de ese nombre y no como "resto".

**E. `texture/action_memory.rs:132-155`** (`Drop for Pass`). Escribir `user_us` y `kernel_us` por separado en vez de `active_us = u+k`; `copystat::thread_times()` ya los devuelve separados. Eso responde el punto 3 por pasada sin perf de kernel.

**F. Medidor (fuera del repo).**
- `sampler.py`: agregar `minflt`/`majflt` por hilo (`/proc/<tid>/stat`, campos 10 y 12) en las líneas S, para atribuir fallos de página a los traductores.
- Si se puede bajar `kernel.perf_event_paranoid` a 1, grabar `perf record -e cpu-clock` sin `:u` para ver la CPU de kernel (por ejemplo `clear_page_*`, `do_anonymous_page`, `rwsem_*`).
- Call-graph: con el código PE de Rust bajo Wine, perf no puede desenrollar DWARF. Haría falta compilar el diag con `-C force-frame-pointers=yes` y `--call-graph fp`. Es opcional; con B–E alcanza.
