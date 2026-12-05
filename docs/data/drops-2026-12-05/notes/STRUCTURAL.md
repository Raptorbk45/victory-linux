# Tres cambios estructurales: menos trabajo en las ráfagas, no otra ubicación

Repo `.scratch/victory-xmem` en `cbd2958`. Todo es de solo lectura.

Etiquetas:
- **[M] medido**, con la fuente al lado.
- **[L] leído**, en el código.
- **[I] inferido**.

Fuentes:
- `/tmp/game-run-tl.log` (diag, por defecto, 21:42 UTC): segundos lentos = 15 segundos con <20 fps y ≥1000 draws; fluidos = 170.
- `/tmp/game-run-streamed0.log` (`VICTORY_STREAMED_REFRESH_MB=0`, solo cuenta).
- `/tmp/game-run-engines.log` (`VICTORY_TEXTURE_COSTS=1`).
- Las capturas `tl/tl.105`/`tl.110` y sus `lane.tsv`.
- `runs/why-drops/REPORT.md`, `runs/rgp-caps/{TEX-COST,UM-FLUSH}.md`, `docs/drops-2026-12-04.md`.
- Scripts en `/tmp/opencode/vw/`.

## 0. Cuánto trabajo de texturas está hoy en el camino crítico [M]

En los segundos lentos de `tl` (frame de 83 ms, 13,1 fps):

| Tramo crítico | ms/frame | Fuente |
|---|---:|---|
| Pasada por índice en el primer bind, que frena la traducción del escritor (B1) | ~15 de 19,5 de `value_ms` | `RESULT.md` |
| Refresco de texturas al enviar, en el lane (`submit: refreshes`) | 11,9 | spans del lane en `lane.tsv`, 8 frames lentos (fluidos: 1,5) |
| `submit: the lists' steps` (pasos diferidos, incluidas copias y subidas) | 20,0 | ídem (fluidos: 1,3) |
| `texture_ms` de `stats: frame` (refresco en el lane), ventana 21:44:01–06 | 12,1 (35,7 MB/frame) | log |
| Mapeos del título en el lane (`Job::Map`): `worked_map_ms` | 20,4, que se reparte en 13,2 vaciando la cola y 7,2 aplicando | `lane_stood` + `page-mapping copies` |

**Total:** el trabajo de texturas (pasada + refresco) suma ≥27 ms/frame del camino crítico, y los mapeos 20 ms/frame más. Las piezas chicas de `FIX-HEAP-TEXTURES.md` atacan solo una parte de los 15 ms de B1.

---

## 1. Hacer menos: volver a subir solo lo que el título escribió

### 1.1 Cuánto escribe el título y cuánto procesamos nosotros

**Lo que escribe el título (cotas superiores, todo tipo de dato) [M]:**

| Fuente | Segundos pesados (`texture_mb` > 10) | Livianos |
|---|---:|---:|
| Páginas de 64 KiB que completa DirectStorage (`streamed_pages` × 64 KiB, `streamed0`) | **44,9 MB/frame** (n=18) | 1,8 |
| Páginas que el título mapea (`lazy pages … mappings`, `tl`, 21:44:03→21:44:13): 76.069 en 10,6 s | ~7.200/s ≈ 450 MB/s ≈ **~37 MB/frame** a 12 fps | — |

Son **todos** los datos del streaming (mallas, audio, texturas). **No hay contador** de cuántos de esos bytes caen bajo texturas ya subidas.

**Lo que procesamos por frame** en segundos pesados:

| Trabajo | MB/frame | Fuente |
|---|---:|---|
| Refresco al enviar: lectura, hash y destilado (`texture_mb`) | 16,6 (`streamed0`), 20,3 (`engines`), 35,7 (`tl` 21:44:06) | [M] |
| ↳ de eso, staging de la pasada por índice (`picked_mb`) | 10,5 de 12,0 | [M] `streamed0` |
| Miradas de huella que **no encontraron cambio** (`looks_same` × 48 KiB) | 485–1.183 por frame → **23–55 MB/frame** | [M] `tl` 21:44:06 / 21:44:11 |
| `compare_source` en la pasada: lee y hashea **la textura entera** antes de decidir si la vuelve a subir | ~35 MB/frame (≈ 187 re-subidas/frame × ~0,19 MB de media) | [I] desde `written_uploaded_again` 187,4 y `texture_mb` 35,7 |
| **Total procesado** | **~75–125 MB/frame** | [I] |

- **Cociente procesado/escrito [I]: ≥2× contra *todo* lo que escribe el streaming.** Contra lo que cae bajo texturas, que es una fracción desconocida, es mayor. **No se puede afirmar 5–10× sin el contador de §1.5.**
- **Desperdicio puro [M]:** las 485–1.183 miradas por frame que no encuentran cambio (`looks_changed` 10–24) son 23–55 MB/frame leídos y hasheados **para nada**.
  - `looks_told` = 0 en toda la corrida: **nunca** se usó un aviso de escritura para evitar una mirada.

### 1.2 ¿Re-subimos la textura entera? Sí [L + M]

- **Pasada por índice** (`draw.rs:4497-4611`). Para cada slot re-escrito:
  1. `compare_source` lee y hace `digest` de **todo** desde `first` (`texture.rs:2261-2305`, `read_there` de `layout.bytes_from(from)`);
  2. si cambió, `readable` → `staging()` **nuevo** con `once = true` (`texture.rs:2595`), porque la pasada hace `unstage` después de cada subida (`draw.rs:4701`);
  3. al enviar, `refresh_timed` con `alone`: como no hay hash, cae a los caminos enteros (`texture.rs:2026-2065`): `digest` de todo + `detile` de **todos** los niveles y slices (`detile`, `:2069-2086`);
  4. `finish_refresh` → `first_upload` → `levels = u32::MAX` → `CopyTextureRegion` de **todos** los sub-recursos (`:1555-1572`, `record`).
  - **Una escritura de un mip cuesta dos lecturas enteras, dos hashes enteros, un destilado entero y una subida entera.**
- **Texturas muestreadas por tabla** (staging que se conserva):
  - *Memoria con write-watch* (`watch::writes(.., false)`): cualquier página escrita → `copy_mapped` de **todo** + `detile` de **todo**, sin hash (`:1917-1937`).
  - *Memoria con guardas* (vistas): `refresh_levels` (`:1697-1802`) sí trabaja **por nivel**: cruza las páginas escritas con los rangos de cada mip y solo lee, hashea y destila los niveles tocados. Pero solo vale para `Tex2d`, 1 slice, sin MSAA y ≤32 footprints; si no, `Levels::Whole`.
  - **[M]** En toda la corrida `tl`: "texture versions: … **0 partial updates**". En la práctica la vía por nivel nunca subió una parte: o todo estaba igual (403 GiB "skipped") o fue entero.
  - *Parcialmente mapeada, dispersa o en la tarjeta*: lectura y `digest` enteros (`:1988-2044`).
- **¿`digest` confirma cambios que `watch` ya sabe?**
  - En la vía con write-watch, **no** hay hash: se confía en el watch.
  - En la pasada, `compare_source` hashea entero **aunque** la escritura venga de un completado de DirectStorage conocido (`written_slots`, `"storage"`). El hash existe para filtrar re-escrituras iguales: según el comentario de `texture.rs:2246`, 398 de 787 re-subidas de un frame eran idénticas.
  - Las miradas (`fingerprint_blank`, 3×16 KiB) se hacen donde el watch no responde: memoria de la tarjeta, sin vigilar, o re-miradas `RECHECK_FRAMES` después de cada subida entera.
  - **[I]** Las miradas crecen con las re-subidas: 187 re-subidas/frame × varias re-miradas ≈ 500–1.200 miradas/frame.

### 1.3 Diseño: actualización por sub-recurso y por bloque de páginas escritas

**[L] Qué ya existe:**
- `victory-formats/src/texture.rs` tiene la disposición completa:
  - `Layout::offset(mip, x, y, z)`;
  - `mips[i].offset`, `pitch`/`rows`, `slice_size`, `alignment` (el bloque de swizzle, 64 KiB en los modos `SW_64KB_*`);
  - la cola de mips (`tail`) y `bytes_from`.
- `Layout::detile(tiled, mip, slice, linear, pitch, depth_pitch)` destila por sub-recurso.

**Mapeo de páginas escritas → región destilada** (función nueva en `victory-formats`, por ejemplo `Layout::blocks_written(ranges) -> Vec<(mip, slice, Rect)>`):
1. `slice = off / slice_size`; `o = off % slice_size`.
2. El mip es el que cumple `m.offset ≤ o < m.offset + pitch·rows·bpe` (de mayor a menor offset: la cola va en 0).
3. En modos de 64 KiB, un bloque es un rectángulo de `block[0] × block[1]` elementos: `idx = (o − m.offset) / alignment`, `bx = idx % (m.pitch / block[0])`, `by = idx / (m.pitch / block[0])`. El XOR de swizzle (`flips`, `xor`) solo permuta **dentro** del bloque (`row`/`column`, `:639-657`), así que el rectángulo del bloque es exacto.
4. Con bloques de 4 KiB o 256 B, una página de 64 KiB cubre varios bloques consecutivos: se unen los rectángulos.
5. El bloque de la cola contiene varios mips chicos: se marcan todos los de la cola.
6. En 3D grueso, el bloque es un ladrillo con profundidad `block[2]`.

**Destilado de una región:** `Layout::detile_rect(tiled, mip, slice, rect, linear, pitch)`, la misma `walk` (`:728-`) restringida a `x ∈ [x0, x1)`, `y ∈ [y0, y1)`.

**Subida:**
- Un staging del tamaño de las regiones sucias (`pool::staging` por rangos).
- Un `CopyTextureRegion` por región: `DstX/DstY` y `pSrcBox` en texeles; en BC, el rectángulo del bloque ya es múltiplo de 4×4.
- Lugares a tocar:
  - `Staging`/`PreludeUpload` (`texture.rs:1490-1637`): `record` ya itera sub-recursos y saltea los que no cambiaron (`sent`); hay que agregarle una lista de cajas por sub-recurso;
  - la pasada (`draw.rs:4497-4734`): no hacer `unstage` + staging nuevo en cada re-subida, sino un "staging de regiones";
  - `refresh_timed` (`texture.rs:1908-2066`): en la vía con write-watch, usar `written` (páginas) en lugar de leer todo.

**Detección de cambio sin hash entero:**
- Un hash **por página de 64 KiB** guardado con la copia host (`Held`, `resource.rs`): 16 B por página, ~0,03 % de la textura.
- Solo se leen y hashean las páginas escritas. Si su hash coincide, no hay subida. Así se conserva el filtro de "re-escrituras iguales" sin leer la textura entera.

**Sin miradas ciegas donde hay aviso:**
- Los completados de DirectStorage ya dan el rango exacto (`inplace::texture_write(at, len, "storage")` → `written_slots`). Los mapeos dan el rango (`remapped`).
- Para un slot cuya memoria tiene esos avisos, la re-mirada posterior a la subida no hace falta: el aviso es la fuente de verdad.
- Las miradas quedan solo para memoria sin vigilar (de la tarjeta), con la auditoría actual (`AUDIT_FRAMES`) como red.

### 1.4 Invariante, riesgo, calidad

- **Invariante:** después de cada subida, cada región de cada sub-recurso de la copia host es igual a `detile(memoria del título)` en el momento de la lectura, para toda región cubierta por una escritura notificada desde la subida anterior.
  - Las regiones no escritas ya son iguales: la copia host conserva la subida previa, que estaba completa.
  - Se apoya en que **toda** escritura llega notificada: watch, guardas, completados de DirectStorage, mapeos, o escrituras de GPU (`landed()` → `written_slots`).
  - Una escritura no notificada la detecta solo la auditoría (hash entero cada `AUDIT_FRAMES` frames, como hoy en `refresh_timed`).
- **Riesgos:**
  - Medio-alto en la geometría de regiones: cola de mips, 3D grueso, modos de 4 KiB, BC. Se mitiga con un test de propiedad: para cada modo y formato, `detile_rect` de todas las regiones debe ser igual a `detile` entero (como `addresses_are_a_bijection_and_copies_round_trip`, `victory-formats/src/texture.rs:1215`).
  - Riesgo de que una escritura no notificada quede vieja hasta la auditoría: hoy pasa lo mismo con la vía por nivel.
- **Calidad: sin pérdida.** Los bytes subidos son idénticos, solo se omiten los que no cambiaron.

### 1.5 Contador mínimo antes de construir

**Sin código, en la próxima corrida:**
- `VICTORY_TEXTURE_LEDGER=1`: "uploads recorded per frame: by path … MB" y "level copies".
- `VICTORY_TEXTURE_COSTS=1`: etapas por MB.
- `VICTORY_ROOM_TIMING=sum`: fases de la pasada.
- `VICTORY_STREAMED_REFRESH_MB=0`: `streamed_pages`, `picked_mb`.

**Código chico** (release, apagado salvo `VICTORY_QUEUE_STATS`), una línea `stats: texture_work` por segundo:
- **`written_mb`**: en `HostHeap::written_slots` (`descriptor/host.rs:~2370`), por cada slot hecho due por una escritura, sumar `min(end, slot_end) − max(at, slot_at)`. Son los bytes escritos **dentro** de la textura.
- **`span_mb`**: el `title_span` de esos mismos slots.
- **`compare_mb`**: bytes que lee `compare_source`.
- **`looks_mb`**: bytes de `fingerprint_blank`.
- **`refresh_mb` por camino**: `alone` / `watched` / `levels` / `partial` / `scattered` / `whole`, en `refresh_timed`.

**Qué decide:**
- Si `(compare_mb + looks_mb + refresh_mb) / written_mb` es **≥4** en los segundos pesados, el diseño vale.
- Si `span_mb / written_mb` es grande (se escriben partes de texturas), conviene la granularidad por bloque.
- Si ≈1 (se escriben texturas enteras), solo conviene quitar la doble lectura (`compare_source` + refresco) y las miradas ciegas.

### 1.6 Potencial [I]

- Del trabajo de texturas en el camino crítico (~27 ms/frame: B1 ~15 + refresco en el lane 12):
  - con cociente 2× se eliminaría ~50 %, es decir **−13 ms/frame**;
  - con 4×, **−20 ms/frame**.
- Solo quitar la doble lectura y las miradas ciegas (sin granularidad por bloque): la mitad de los bytes de la pasada (`compare` + miradas son ~60–90 de ~100 MB/frame) → **−5 a −8 ms/frame** de B1.
- Además baja la CPU total de los hilos de ayuda: ~0,9 ms/MB (`TEX-COST.md` §2), unos 18–32 ms/frame de CPU en los pesados. Eso también aliviaría la contención con DirectStorage.

---

## 2. Llevar el trabajo a la GPU

### 2.1 Qué existe [L]

- **La GPU ya lee la memoria del título por dirección.** `um.rs` muestra los pools del título en arenas y espejos con dirección de GPU = dirección de CPU (`gpu_at`). Los shaders traducidos leen buffers del título así.
- **Ya tenemos compute propios en HLSL**, compilados con DXC y ejecutados en nuestras listas: `host/send.rs` (`SCATTER`, `ByteAddressBuffer`/`RWByteAddressBuffer`), `host/awake.rs`, `host/rtbench.rs`.
- **No existe destilado en GPU.**
  - `detile` solo aparece en CPU: `victory-formats/src/texture.rs:701`, `texture.rs`, `texture/ahead.rs`, `pool.rs`.
  - `texture/ahead.rs` ("uploads ahead") solo cambia **la cola**: sigue leyendo y destilando en CPU, y copia en una cola aparte.
  - `inplace.rs` coloca *buffers* sobre memoria del título; las texturas tienen que ser row-major de un nivel (`:24-26`), así que no sirve para texturas con tiles.
  - El PR #47 / `dbd059f` (`GpuWritten`, `KEEP_GPU_WRITTEN`) trata de **no pisar** lo que escribió una copia de GPU. No destila.
- **La disposición de la consola está entera en `victory-formats`:** patrones de swizzle RB+ (`texture/patterns.rs`), `flips`, `xor`, cola y `offset()`. Se puede portar a HLSL: es aritmética de bits sobre tablas por modo.

### 2.2 Diseño

1. Por textura a refrescar: un dispatch que lee los bytes con tiles desde la dirección del título (SRV de buffer crudo con la GPU VA de la arena/espejo, o una vista raíz) y escribe **filas lineales** en un buffer de staging en la GPU (UAV). Por cada elemento: `offset(mip, x, y, slice)` con las tablas del modo en un constant buffer.
2. `CopyTextureRegion` de ese buffer a la copia host, como hoy desde el staging de CPU.
   - **Hace falta así porque los formatos BC no se pueden escribir como UAV**, así que no se escribe la textura directo.
3. Todo dentro del **prelude de la misma lista** que hoy graba la subida. El orden en la cola es el mismo, y la GPU lee la memoria **cuando ejecuta**, después del trabajo anterior en la cola. Es más fiel a la consola que leer al preparar el envío.

### 2.3 Qué se pierde y qué cuesta

- **El `digest` de CPU para detectar cambios.**
  - Donde hay aviso (watch, guardas, DirectStorage, mapeos), alcanza con el aviso: es la misma condición que en §1.3.
  - Donde no hay aviso: un compute que hashea en GPU y deja el resultado en un buffer de lectura (se ve un frame después, como hoy las re-miradas). Si no, se copia siempre: más GPU, sin pérdida de calidad.
  - Se pierde el filtro "re-escritura igual → no subir" (~50 % según el comentario de `texture.rs:2246`): se copia igual. **Solo cuesta GPU.**
- **Visibilidad de páginas.**
  - Hoy, sin `LAZY_HIDDEN`, toda página atada ya se muestra a la tarjeta (`8aec563`; `UM-FLUSH.md` §1). Leerla desde la GPU no agrega operaciones VA.
  - **Con `VICTORY_LAZY_HIDDEN=1`**, el arreglo de mapeos de `docs/drops-2026-12-04.md`, cada página de textura que lea la GPU necesita `lazy::want` y una operación VA (~40 µs). Unas ~600 páginas/frame serían **~24 ms/frame más** de vaciado en `vkd3d_queue` [I]. **Es incompatible con HIDDEN** salvo que esas páginas ya se muestren por otro motivo.
- **Costo en GPU [I].** Leer 35–90 MB/frame de memoria del sistema por PCIe (~15–25 GB/s efectivos) y escribirlos en VRAM son ~2–6 ms/frame de GPU.
  - En los lentos la GPU está ocupada el **19 %** del tiempo de las paradas [M] y `drm-engine-gfx` es de 32 ms en frames de 61–83 ms [M, `drops-2026-12-04.md`]: hay margen.
  - Pero esa GPU extra alarga los vuelos, y el lane espera valores que esos vuelos escriben.
  - **Falta medirlo** con un microbenchmark (`host/rtbench.rs` ya tiene uno de lecturas de memoria del título).
- **Cobertura:** los modos XOR ya no se suben hoy (`texture.rs:2526`). MSAA no se usa. Hay que cubrir todos los modos `addressable()`.

### 2.4 Potencial, riesgo, calidad

- **Saca de la CPU [I]:**
  - **todo** el refresco al enviar: en `engines`, en los pesados, lectura 5,3 + hash 2,6 + destilado 9,3 = 17,2 de 21 ms/frame sumando hilos [M]. En el lane, `submit: refreshes` 11,9 ms/frame [M];
  - además, `compare_source` de la pasada si se deja de comparar en CPU: ~40 % de su CPU según perf (`LONG-CALLS.md`).
  - Techo en el camino crítico: **−12 (lane) −6 (B1) ≈ −18 ms/frame**, a cambio de +2–6 ms/frame de GPU.
- **Riesgo alto:**
  - un shader nuevo que reproduzca la disposición bit a bit;
  - sincronización (prelude, `GpuWritten`, bakes);
  - el choque con `LAZY_HIDDEN`;
  - dos caminos (CPU y GPU) que hay que mantener iguales.
  - Se verifica con un test de igualdad GPU contra CPU (`Layout::detile`) en todos los modos y formatos.
- **Calidad:** sin pérdida si el destilado es exacto (bit a bit).
- **Esfuerzo:** alto (semanas).

### 2.5 Contador o experimento mínimo antes

1. **Mezcla de modos y formatos por bytes refrescados.** En `refresh_timed`, un histograma `(swizzle, element_bytes, bc, slices > 1, tex3d)` → MB/s, para saber qué modos cubrir primero. Lo más probable es que `SW_64KB_*_X`, 2D y BC concentren casi todo [I].
2. **Microbenchmark.** Un compute de destilado de **un** modo (el más frecuente) contra `Layout::detile`, leyendo la memoria del título por dirección: GB/s y ms de GPU por MB. Se monta sobre el banco de `host/rtbench.rs`.
3. **Cuánto del refresco del lane se gana:** ya medido, 11,9 ms/frame de `submit: refreshes` en los lentos. Alcanza.

---

## 3. Mapeos asincrónicos: la opción C de `UM-FLUSH.md` (hilo que vacía por delante)

### 3.1 Números de hoy [M] (`tl`, por defecto, sin `LAZY_HIDDEN` ni `DELAY_VA`)

| | Lentos (n=15) | Fluidos (n=170) |
|---|---:|---|
| `worked_map_ms` (lane en `Job::Map`) | **20,4** | 3,5 |
| ↳ vaciando la cola de vkd3d antes de mapear (`page-mapping copies … ms draining`) | **13,2** | 2,7 |
| ↳ aplicando el mapeo en el lane (`ms applying`) | **7,2** | 0,8 |
| Copias de mapeo por frame / páginas / mostradas a la tarjeta | 2,8 / 605 / 333 | 1,0 / 54 / 26 |
| RADV por frame: `flush_ms` / `va_ops` / `va_ms` / `ioctl_ms` / `submit_ms` | 22,6 / 729 / 26,2 / 20,1 / 42,8 | 1,8 / 54 / 3,2 / 15,9 / 17,9 |
| `flush_wait_ms` (espera de `um->lock` en el vaciado) | 3,65 | 0,23 |

Antecedente medido (`drops-2026-12-04.md`): `VICTORY_LAZY_HIDDEN=1` + `RADV_UM_DELAY_VA=1` bajó el mapeo del lane de 16,7 a **9,1–9,4 ms/frame**, con el frame en 51–56 ms contra 61–64.

### 3.2 Cuánto sacaría C [L + I]

- **Qué hace C** (`UM-FLUSH.md` §4C):
  - un hilo de RADV aplica las operaciones VA apenas se marcan (`um_dirty`);
  - `vkQueueSubmit2` solo espera hasta que esté aplicado "todo lo sucio antes de mí";
  - los ioctls se hacen sin `um->lock`.
- **El lane espera en `Job::Map` a que vkd3d haya enviado lo anterior** (13,2 ms/frame). Ese envío está dominado por el vaciado (22,6 de 42,8 ms/frame de `submit_ms`).
- **Origen de las operaciones [M]:** 729 operaciones VA/frame en los lentos, de las cuales **333 son páginas mostradas por los propios `Job::Map`**. El resto, ~400/frame, viene sobre todo de `XMemMapPhysicalPages` en hilos del título (streaming), que ocurren **antes y en otro hilo**.
- **[I] Lo que C puede ocultar:**
  - **Las de los hilos del título (~55 %):** tienen ventaja de tiempo (el título mapea mientras el lane está en otra cosa). Su parte del vaciado (~0,55 × 22,6 ≈ **12 ms/frame** en `vkd3d_queue`) puede salir del envío, y con ella parte de los 13,2 ms que el lane espera vaciando. Estimación: **−4 a −8 ms/frame del lane.**
  - **Las de los propios `Job::Map` (~45 %):** no tienen ventaja. El mapeo se aplica y el envío siguiente, que lo lee, va enseguida, así que el envío espera igual. Coincide con #365: quitar el vaciado solo movió la espera.
  - **Los 7,2 ms "aplicando"** son CPU del lane más esperas de `um->lock`, porque el vaciado lo tiene tomado durante los ioctls (`flush_wait_ms` 3,65). Con C haciendo los ioctls sin el lock, bajaría la parte de espera: **−1 a −3 ms/frame**.
- **Total [I]: −5 a −10 ms/frame del lane** en los lentos. **No reduce trabajo:** solo lo mueve fuera del camino mientras el hilo le gane al envío.
- **Superposición con lo medido:** HIDDEN + DELAY_VA ya sacan ~7–8 ms/frame (medido). Con ambos puestos, `va_ops` y `va_ms` bajan y C tiene menos para ocultar. El potencial de C **encima** de HIDDEN + DELAY es probablemente de **−2 a −5 ms/frame** [I].
- **Invariante:** toda página que lee un CS está aplicada en el VM antes de ese CS. C lo garantiza con una generación: el envío espera `flushed_gen ≥ dirty_gen` leído al empezar. Las operaciones de un mismo rango se aplican en orden porque hay un solo hilo y una FIFO.
- **Riesgo:** medio, en RADV. Concurrencia sobre los árboles `aliases`/`shown`, ioctls sin lock, y un mapeo posterior del mismo rango tiene que esperar o reemplazar al anterior. El parche de Mesa no se publica.
- **Calidad:** sin efecto.

### 3.3 Contador mínimo antes

En `.scratch/mesa-stats` (`radv-um-stats.diff`):
- **Ventaja de tiempo por operación:** guardar `os_time_get_nano()` en cada `um_dirty` (por lote). En `flush_locked`, acumular un histograma del tiempo entre que se marcó y que se vacía (<1 ms, 1–5, 5–20, >20) y sumar cuántas operaciones tenían ventaja de **más** que su costo (~40 µs × operaciones del lote).
- **Origen por hilo:** cuántas operaciones marcó el hilo del lane (pasar `gettid()` del lane en una variable de entorno o comparar con el hilo del primer `Job::Map`) contra otros hilos.

Si la fracción "con ventaja suficiente" × `va_ms` es **<5 ms/frame** en los lentos, con HIDDEN + DELAY puestos, C no vale el riesgo.

---

## 4. Comparación y recomendación

Segundos lentos de `tl` (frame de 83 ms):

| Cambio | Qué ataca (medido) | Podría sacar, ms/frame del camino crítico | Base | Esfuerzo | Riesgo | Calidad |
|---|---|---:|---|---|---|---|
| **1. Re-subir solo lo escrito** (sin doble lectura, sin miradas ciegas, por bloque) | B1 ~15 + refresco en el lane 11,9, más CPU de ayudantes | **−5 a −8** solo quitando la doble lectura y las miradas; **−13 a −20** con granularidad por bloque si el cociente es 2–4× | [I] sobre [M]. El cociente escrito/procesado **no está medido** (≥2× contra todo el streaming) | Medio (doble lectura y miradas) / alto (por bloque) | Medio / medio-alto (geometría de regiones; la auditoría como red) | Sin pérdida |
| **2. Destilado en GPU** | Refresco en el lane 11,9 + parte de B1 (~6) | **−12 a −18**, a cambio de +2–6 ms de GPU | [I] sobre [M]; el costo en GPU **no está medido** | Alto | Alto (shader bit a bit, sincronización, choque con `LAZY_HIDDEN`) | Sin pérdida si es exacto |
| **3. Hilo que vacía por delante (C)** | `Job::Map` 20,4 (13,2 vaciando + 7,2 aplicando) | **−5 a −10** sin HIDDEN/DELAY; **−2 a −5** encima de ellos, que ya sacan −7–8 medidos | [I] sobre [M] | Medio (RADV) | Medio | Sin efecto |

**Recomendación:**

1. **Medir primero 1**, porque es lo más barato de confirmar y lo que más mueve con menos riesgo.
   - Una corrida release en la escena del arresto con `VICTORY_QUEUE_STATS=1 VICTORY_TEXTURE_LEDGER=1 VICTORY_TEXTURE_COSTS=1 VICTORY_ROOM_TIMING=sum VICTORY_STREAMED_REFRESH_MB=0`, más la línea `stats: texture_work` de §1.5 (~40 líneas de código, apagada por defecto).
   - **Criterio:** si `(compare_mb + looks_mb + refresh_mb) / written_mb ≥ 4` y `span_mb / written_mb ≥ 2`, construir 1 completo. Si no, solo la parte barata: quitar `compare_source` cuando la escritura viene de DirectStorage o de mapeo con rango conocido (comparando solo las páginas escritas), y quitar las re-miradas de slots con aviso.
2. **2, en la misma corrida:** el histograma de modos y formatos (§2.5.1) cuesta casi nada. El microbenchmark de un modo en GPU va solo si 1 resulta insuficiente: 2 es el de mayor techo y mayor riesgo, y choca con `LAZY_HIDDEN`.
3. **3:** primero dejar `VICTORY_LAZY_HIDDEN=1` + `RADV_UM_DELAY_VA=1` (ya medidos: −7–8 ms/frame) y agregar el histograma de ventaja de tiempo de §3.3. Construir C solo si ese histograma promete ≥5 ms/frame **encima** de ellos.

**Sobre la combinación [I]:** 1 y 3 atacan tramos distintos del lane (texturas contra mapeos) y se suman. 2 y 1 se solapan: si 1 baja mucho los bytes, el beneficio de 2 cae en proporción.

---

## 5. Validación de la corrida 1

Corrida: `/tmp/game-run-pass0.log`, release, commit `3f7c3e5`, con `VICTORY_QUEUE_STATS=1`, `VICTORY_ROOM_TIMING=sum` y `VICTORY_STREAMED_REFRESH_MB=0`. Segundos lentos: fps<20 y >800 draws, n=14, fps 15,3. El script es `/tmp/opencode/vw/p0.py`, sobre el log sin códigos ANSI.

### 5.1 ¿Qué ve `written_mb`? [L]

`written_mb` se suma en `HostHeap::written_slots` (`descriptor/host.rs:2377-2457`). Esa función procesa **solo** la bandeja `content`, que se llena desde `descriptor::host::texture_writes`, que a su vez solo llama `inplace::texture_write` (`inplace.rs:611-628`). Además:
- `texture_write` sale enseguida si las páginas no están en `OBSERVED` (`:616`);
- en `written_slots` se cuentan solo los slots **ya subidos** (`uploaded`, `:2428-2435`) y **no leídos por tabla** (`tabled_lately`, `:2422-2423`).

Cada vía de cambio de contenido, una por una:

| Vía | Cómo nos enteramos | ¿Pasa por `content` → `written_mb`? | ¿Hace due al slot? |
|---|---|---|---|
| **CPU del título, memoria de vistas con guardas** | Falta de página en un bloque protegido (`watch.rs:1591`, `1636`, `3045`) → `texture_write(…, "cpu fault")`, a bloques de `BLOCK` | **Sí** | Sí, en el acto |
| **CPU del título, memoria con write-watch** (no de vistas) | Solo se consulta (`watch::writes(.., false)`) en `refresh_timed` y en el `notified` de la pasada. No se empuja nada | **No** | Solo si una mirada o un refresco lo consulta. **[M]** `looks_told` = 0 y `refresh_watched_mb` = 0 en toda la corrida: esta vía no aparece en estas escenas |
| **Nuestro DirectStorage** (`victory-hle/src/modules/dstorage.rs`) | Escribe **directo en la memoria del título**: `kernel_writing` (`:1548`, lectura de archivo) y, al terminar, `stream_completed` (`:1564`, `:1621`). Ese llama a `note_streamed`, a `writing` (→ `remapped`) y a `texture_write(…, "storage")` (`watch.rs:2679-2686`) | **Sí** la parte `"storage"`, si la página está en `OBSERVED` y el slot ya estaba subido | Sí (dos veces: por `content` en el acto y por `remapped` en el frame siguiente) |
| **Copias del título hechas por nosotros en CPU** (`copy_mapped` con destino en el título) | `texture_write(…, "copy")` (`host.rs:7532`, `7553`) | **Sí** | Sí |
| **Escrituras de la GPU sobre memoria del título** (shaders en el lugar, copias aterrizadas) | `watch::card_wrote` (`host.rs:2686`) → `remapped` | **No** | Sí, por `remapped` (frame+1) |
| **Lecturas de archivo del título** (`files.rs:538`, `583`) | `kernel_writing` → `remapped` | **No** | Sí, por `remapped` |
| **Re-mapeos de páginas** (`XMemMapPhysicalPages`, `CopyPageMappings` → `bind::apply` → `title_memory_remapped`) | `title_memory_changed` → `remapped` (`watch.rs:2937-2940`) | **No** | Sí, por `remapped`: `texture_slots_remapped` (`descriptor/host.rs:2348-2367`) |
| Bloques vaciados (`moved`) | `MOVED` | No | Sí |

**Conclusión [L]:** `written_mb` es una **cota inferior**. No ve:
- los re-mapeos de páginas;
- las escrituras de GPU;
- las lecturas de archivo;
- la parte "remapped" del streaming;
- las primeras subidas (excluidas a propósito);
- los slots leídos por tabla.

**Volumen de lo que no ve [M]** (ventanas de 5 s que solapan segundos lentos; contadores acumulados de la línea `textures picked by index, the queue` y otras):

| Vía no contada | Por frame en las ventanas lentas |
|---|---|
| Slots hechos due por `remapped` (`STALE[3]`, "slots made due by them") | **130–203** (ventanas 160–175 s); 7–20 en las primeras |
| Rangos `remapped` anotados (`STALE[1]`) | 660–1.089 |
| Páginas de `Job::Map` (`page-mapping copies … pages`) | **511** (314 mostradas) ≈ 32 MB/frame de páginas |
| Mapeos del título (`lazy pages … mappings`) | 147–379 páginas ≈ 9–24 MB/frame |
| DirectStorage completado (`streamed_pages`) | **827 páginas/frame ≈ 52 MB/frame** (todo tipo de dato; solo la parte en texturas ya subidas y observadas llega a `written_mb`) |

**Para comparar:** los slots que **sí** cuenta `written_mb` son 69–133 re-subidos por frame (`written_uploaded_again`), con 2,9 MB/frame escritos dentro, ~25–40 KB por slot, sobre 19,7 MB/frame de texturas enteras.

**Cociente honesto [I]:** procesado 50,0 MB/frame (`compare` 16,0 + miradas 12,6 + `refresh_alone` 20,2 + niveles 1,0 + entero 0,2).
- **Cota superior: 17×**, si los re-mapeos no cambiaron bytes de texturas.
- **Cota inferior: ~1,2×**, si los 130–200 slots re-mapeados por frame cambiaron enteros (~0,2 MB de media cada uno → hasta ~40 MB/frame más).
- **No se puede afirmar "procesamos 17× lo escrito".** Lo que está medido es que **las escrituras de contenido notificadas** son 2,9 MB/frame dentro de 19,7 MB/frame de texturas (6,8×). Los re-mapeos, que en estas ventanas hacen due a **más** slots que las escrituras, quedan sin medir en bytes.

### 5.2 Qué produjo los 50 MB/frame

**Lo que está medido [M]** (fases y llamadas de la pasada en el ledger, medias de los segundos lentos; `picked_textures` en ventanas de 5 s):

| Trabajo | Llamadas/frame | MB/frame | ms/frame en la pasada | Qué encontró |
|---|---:|---:|---:|---|
| Miradas (`fingerprint_blank`) | 743 | 12,6 | 9,8 / 5,2 (dos ventanas) | **`looks_same` 217–1.269, `looks_changed` 2–47: >90 % sin cambio.** `looks_told` 0 |
| `compare_source` (lectura entera + digest) | 352 | 16,0 | 6,2 / 4,8 | 63/frame "left as the host copy held them" (**18 %** igual); el resto sigue a subida |
| Primeras subidas "por delante" (`ahead`, texturas nuevas que ninguna lista usó) | 131 intentos (fase `ahead`); 27–262 subidas/frame por ventana | **1–9 MB/frame** por ventana | 0,7 / 0,9 | Primera subida, inevitable |
| Subidas desde la pasada (`stage` → staging nuevo) | 161 | dentro de `refresh_alone` 20,2 (junto con `ahead`) | **9,5 / 13,6** | Re-subidas (contenido escrito, re-mapeos, miradas que cambiaron) y primeras subidas que no van por `ahead` |
| Vistas y texturas host (`view`) | 1.058 | — | 3,9 / 6,6 | — |
| Slots due por frame | 805 | | | 63 quedan como estaban |

**Cómo un slot llega a due sin escritura contada [L]:**
1. **`remapped`** (re-mapeo, escritura de GPU, archivo, parte del streaming): `changed(slot, frame, frame + 1)`, `descriptor/host.rs:2364`.
2. **Re-miradas después de cada subida entera** (`RECHECK_FRAMES`, `texture_slot_recheck` con `frame + again_in`; `draw.rs:4531-4565`, `4716-4731`). Cada re-subida agenda varias miradas en los frames siguientes. **[I]** Por eso las miradas crecen con las re-subidas: de 2 por frame en reposo a 700–1.270 en las ráfagas.
3. **`later()` con backoff** para memoria no mapeada o parcial, y **`hold`/`room`/`wake`** cuando no hay lugar en la tarjeta. **[M]** `refused` = 0 en estos segundos: sin presión de VRAM.
4. **Texturas nuevas:** un slot nunca subido (primera subida) es due por la escritura de su descriptor. No es "re-subida".

**Reparto de los 50 MB/frame [I con base M]:**

| Categoría | MB/frame | Base |
|---|---:|---|
| Texturas nuevas (primera subida) | ~1–9 | Contador `ahead` por ventana, más primeras subidas en lista **sin contador** |
| Re-subidas de texturas existentes (lectura entera + destilado) | ~11–19 | `refresh_alone` menos `ahead` |
| `compare` antes de re-subir | 16,0 | Solo el 18 % evita una subida |
| Miradas sin cambio | ~12 | >90 % de las miradas |
| **Chequeos que no encontraron nada** (`compare` "igual" + miradas sin cambio) | **≥15** | Ese trabajo no depende de cuánto escribió el título |

En livianos [M]: 0,09 MB/frame escritos, 4,0 procesados, de los cuales 1,6 son miradas y 1,1 `compare`. Es un piso de chequeo en reposo.

**Contador mínimo para separar con exactitud** (apagado salvo `VICTORY_QUEUE_STATS`):
1. **Motivo por slot.** Un campo `reason: u8` en `Waiting` (`TextureQueue`), con valores nuevo / contenido / remapped / re-mirada / backoff / otro. Lo pone `changed()` (agregarle el parámetro desde `written_slots`, `texture_slots_remapped`, `moved`) y `recheck()`/`later()`.
   - En la pasada se suman bytes y llamadas de `looks`, `compare` y `stage` **por motivo**.
   - En `staged()` (`draw.rs:4665`), los bytes subidos por motivo.
   - Línea: `stats: texture_why new_mb content_mb remap_mb recheck_mb …`.
2. **Bytes re-mapeados dentro de texturas.** En `texture_slots_remapped` (`descriptor/host.rs:2353-2367`), igual que en `written_slots`: `overlap(range, span_of(slot))`, separado por origen. Para eso hay que pasar el origen a `remapped(at, len)`: título mapea, GPU escribió (`card_wrote`), archivo (`kernel_writing`), streaming (`writing` desde `stream_completed`).
   - Campos `remap_written_mb` y `remap_span_mb` en `texture_work`.
   - Con esto el cociente queda cerrado: `procesado / (written_mb + remap_written_mb)`.
3. **Re-subidas repetidas.** Contar cuántas veces se sube el mismo slot dentro de 8 frames. Si son muchas, juntarlas (`VICTORY_STREAMED_SLOT_DELAY` ya existe, apagado) ahorra subidas enteras sin tocar la geometría de regiones.

### 5.3 Reevaluación de la opción 1

**Lo que ya se puede afirmar [M]:**
- Los **chequeos** (miradas + `compare`) son **28,6 MB/frame y 10–16 ms por pasada** (de ~36,7). La mayoría no encuentra nada: >90 % de las miradas, 18 % de los `compare` evitan una subida.
- Las **subidas** desde la pasada (`stage`, 161/frame) cuestan **9,5–13,6 ms por pasada**: un costo **por subida**, de ~60–85 µs cada una (staging, pool, `upload_from`). Achicar los bytes no lo baja; bajar la **cantidad** de subidas sí.
- Las escrituras de contenido notificadas re-suben texturas **enteras** cuando se escribió ~15 % de ellas (span/escrito 6,8×).

**Lo que cambia respecto de §1:**
1. **La granularidad por bloque (§1.3) baja de prioridad.**
   - Solo ataca los bytes de las re-subidas por contenido, y los 2,9 MB escritos caen en 69–133 slots/frame. Ahorraría ~hasta 15 MB/frame de destilado y subida en el lane (`submit: refreshes`) **[I]**, pero no el costo por subida en la pasada.
   - Su valor real depende de los re-mapeos (contador 5.2.2): si un re-mapeo cambia unas páginas de una textura, la misma geometría sirve (los rangos `remapped` son exactos); si la cambia entera, no ayuda.
2. **Sube de prioridad: chequear menos.**
   - **(a) `compare` y miradas solo sobre las páginas escritas o re-mapeadas,** con un hash **por página de 64 KiB** guardado en `Held` en vez del hash entero. Para slots que llegan por contenido o por `remapped` se conoce el rango exacto. **[I]** Ataca la mayor parte de los 16 MB de `compare` y de los 4,8–6,2 ms.
   - **(b) Quitar las re-miradas posteriores a una subida** (`RECHECK_FRAMES`) para slots cuya memoria tiene aviso de escritura: guardas, `"storage"`, `"copy"`, `remapped`. Quedan solo para memoria sin aviso. **[I]** Las miradas bajan de 700–1.270 a cerca del nivel de reposo; −5 a −9 ms por pasada.
3. **También sube: subir menos veces.** Juntar re-subidas de un mismo slot dentro de pocos frames ataca los 9,5–13,6 ms de `stage`. **[I]** Depende del contador 5.2.3.
   - **Ojo:** si se difiere la subida a otro frame, la textura se ve en un frame posterior, y eso choca con el requisito de semántica idéntica de `FIX-HEAP-TEXTURES.md` §5.
   - La variante aceptable es juntar **dentro del mismo frame**: varias escrituras sobre el mismo slot, antes del primer bind, dan una sola subida (hoy ya pasa: `changed` toma el `due` menor). Es decir, no hay ganancia sin latencia extra. Si el usuario acepta latencia para texturas de streaming, es otra discusión.

**Potencial revisado [I]:**
- **(a) + (b):** −8 a −14 ms por pasada (de 36,7). B1 es ~40 % de la pasada (`pass_ms` 15,2 contra `inline_ms` 38,6), así que **−3 a −6 ms/frame de B1**. Además −12 a −25 MB/frame de lecturas en CPU (alivia la contención).
- **Granularidad por bloque:** −0 a −15 MB/frame del refresco en el lane, según los re-mapeos. Con ~0,35 ms/MB del lane (`submit: refreshes` 11,9 ms para ~35 MB en `tl`), **−0 a −5 ms/frame**.
- **Calidad:** sin pérdida en (a) y (b), siempre que toda escritura llegue con aviso o quede cubierta por la auditoría (`AUDIT_FRAMES`) y por las miradas que se conservan para memoria sin aviso.

### 5.4 Qué construir primero

1. **Los contadores 5.2.1 y 5.2.2** (motivo por slot, bytes re-mapeados dentro de texturas por origen): ~60 líneas en `descriptor/host.rs`, `draw.rs`, `texture/work.rs` y la firma de `remapped`. Una corrida de 5 minutos en el arresto.
   - Cierran el cociente: `procesado / (written + remap_written)`.
   - Dicen qué fracción de miradas y `compare` viene de re-miradas posteriores a subidas (candidatas a (b)) y cuál de slots con rango conocido (candidatas a (a)).
2. **Si las re-miradas posteriores a subidas son ≥50 % de las miradas: construir (b) primero.** Es el cambio más chico: una condición en `texture_slot_recheck`, `draw.rs:4531-4565`, `4716-4731`. Bajo riesgo, porque la auditoría queda. Contador que debe moverse: `looks_mb` y la fase `fingerprint` del ledger, con `looks_changed` sin cambio.
3. **Después (a):** hash por página en `Held` (`resource.rs`), con `compare_source` restringido a los rangos escritos o re-mapeados. Contador: `compare_mb` y fase `compare`, con "left as the host copy held them" parecido (el filtro de iguales se mantiene).
4. **La granularidad por bloque**, solo si `remap_written_mb + written_mb` resulta ≪ `remap_span_mb + span_mb` (≥3×) **y** el refresco en el lane sigue alto después de (a) y (b).
