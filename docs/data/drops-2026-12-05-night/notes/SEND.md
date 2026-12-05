# De qué está hecho `worked_send` (preparar y enviar, en el lane)

Solo lectura y análisis: no se compiló ni se tocó código. Repo `.scratch/victory-xmem`, HEAD `e404f8c`.
Etiquetas: **[M]** medido, **[L]** leído en el código, **[I]** inferido.
Scripts: `runs/moments/send/{sec.py,tree.py,parents.py}`.
- `sec.py` arma la tabla por segundo de los logs `m-*`.
- `tree.py` calcula el tiempo exclusivo de cada span del lane en las capturas `tl`.

## 0. Qué mide `worked_send` [L]
- `queue/behind.rs:863` `Job::go`: es el tiempo de pared de `Job::Run`/`Job::Joined`, que es `Host::execute_parts` → `send_late`.
- `send_late` (`host.rs:4484`) hace tres cosas:
  1. **`submit(.., late=true)`** (`host.rs:4719`): lock de envío, `waiting for flights it reads from`, `sweep` (cada 1,5 s), write-watch, `refresh_front` (refrescos por delante), los pasos de cada lista (`run_deferred` + `prelude`), el último `flush`, copias en la tarjeta, la espera de los records de los heaps, `make_waiting`/`before_send`, `ExecuteCommandLists` + `Signal`, y "noting what is in the air".
  2. Si hay **≥ 256 listas en el aire** (`LATE_MOST`), **`relay_wait(WHY_MOST)`**: espera a que la GPU termine vuelos. **No es trabajo de CPU: es contrapresión de la GPU.**
  3. `land()`: resetear las listas que ya aterrizaron.
- `preparing_ms` de `stats: second` es `SUBMISSION_US[0]` = `prepared − started`: es justamente el tramo 1, sin el lock, los vuelos ni el sweep.
  - Adentro, `copy_ms` es `PREPARING[0]`: copias de buffers del título, llenados, y el tiempo de pared de los *flush* de refrescos, incluidos los refrescos de texturas que se reparten en hilos dentro del flush.
  - `texture_ms` es `PREPARING[2]`: refrescos de texturas hechos fuera de un flush.
- `gpu_wait_ms` (= `SUBMISSION_US[1]`) y el detalle "waits for their landing … 256 lists in the air X (Y ms)" de la línea `submissions sent ahead per frame` miden el tramo 2.

## 1. Desglose en release (logs `m-*`, `VICTORY_QUEUE_STATS=1`) [M]
Pesados = segundos con fps < 25; livianos = fps ≥ 40. Valores en ms/frame. Columnas: base (3 corridas, n = 60/224) y `PAGES=0 + LAZY_HIDDEN` (`p0h2` + `p0h3`, n = 22/146).

| Sub-etapa de `worked_send` | base pes. | base liv. | p0h pes. | p0h liv. | Fuente |
|---|---:|---:|---:|---:|---|
| **Preparar** (`preparing_ms`) | **11,08** | 3,16 | **9,87** | 3,13 | [M] |
| ↳ copias, llenados y flush de refrescos (`copy_ms`) | 4,17 | 1,19 | 3,31 | 1,19 | [M] |
| ↳ refresco de texturas fuera del flush (`texture_ms`) | 2,40 | 0,03 | 1,84 | 0,03 | [M] |
| ↳ resto sin contador: write-watch, pasos sin timer, `finish_refresh`, preludios, copias en la tarjeta, espera de los records de heaps, `make_waiting` | 4,51 | 1,93 | 4,72 | 1,90 | [M] por diferencia |
| **Espera "256 listas en el aire"** (`WHY_MOST`) | **7,91** | **7,02** | **6,35** | **7,52** | [M] |
| Otras esperas de aterrizaje (sync/present) | 0,00 | 0,16 | 0,00 | 0,21 | [M] |
| Resto: lock, vuelos que lee, sweep, `Execute`+`Signal`, anotar, `land()` | 1,55 | 1,46 | 1,21 | 1,23 | [M] por diferencia |
| **`worked_send` total** | **20,54** | **11,80** | **17,43** | **12,09** | [M] |

Las demás configuraciones dan lo mismo dentro de ±1 ms (`p0`, `p0d`, `hd`, `fewops`): preparar 10,2–11,4 en pesados y 3,0–3,3 en livianos; espera de 256 entre 6,6 y 9,8 en todas.

**Lectura:**
1. **En livianos, ~60 % de `worked_send` es espera de GPU** (7,0–7,5 de 11,8–12,1 ms). La GPU está ocupada el 98 % (`stats: clock busy_percent`). El trabajo real de CPU es ~4,5 ms/frame. [M]
2. **Lo que crece de livianos a pesados es casi todo "preparar":** +6,7 a +7,9 ms. La espera de 256 no crece. [M]
3. **Correlación con `frame_ms` en los pesados** (n = 152, todas las corridas `m-*`) [M]:

   | Variable | Correlación |
   |---|---:|
   | `preparing_ms` | **+0,79** |
   | `copy_ms` | +0,70 |
   | `texture_mb` | **+0,79** |
   | `texture_ms` | +0,49 |
   | resto sin contador | +0,32 |
   | **espera de 256** | **−0,06** |

   La espera de 256 no se mueve con los frames lentos.
4. **Cuánto pesa el lane en el frame pesado** [M]:
   - el lane está ocupado 31–37 ms de 50–58 (`sender busy_ms`);
   - el título espera al lane en el present 2,7–5,3 ms/frame (`title_present_ms`);
   - la GPU está parada con trabajo atrasado en el lane 2,4–3,8 ms/frame (`clock idle_behind_us_ms`).
   - **[I]** Abaratar `worked_send` gana, como mucho, del orden de esas esperas más el solapamiento: **~3–6 ms/frame en pesados**. La pasada en línea del título (`inline_ms` 22–25 ms) sigue siendo la pieza más grande del frame pesado, y no está dentro de `worked_send`.

### Qué texturas refresca el lane en los pesados [M]
`stats: texture_why`, por frame, en pesados:

| Motivo | Subidas (base / p0h) | MB (base / p0h) |
|---|---:|---:|
| `view` | 86 / 67 | 5,6 / 3,9 |
| `remapped` | 95 / 92 | 6,4 / 5,3 |
| `relook`, `content`, `backoff` | ~5–19 | < 0,9 |

- `texture_mb` (bytes que leen los refrescos de texturas al enviar) es 17,7 / 12,8 MB/frame en pesados y ~1 en livianos.
- `texture_work refresh_alone_mb` (destilado entero, sin hash) es 12,9 / 9,2.
- **[I]** El refresco de texturas del lane es el destilado de las subidas que la pasada dejó en staging (`stage`). Cerca de la mitad son `remapped` y algo menos de la mitad `view`. Cuadra con `SLOT-USE-VALIDITY.md` y con `STRUCTURAL.md` §5.2.

## 2. Desglose fino con las capturas diag (`runs/value-waits/tl`, corrida `game-run-tl.log`) [M]
- Spans del hilo `victory-submit` dentro de `the line: a submission/submissions joined`, recortados a los 4 frames de cada captura (entre `a frame ends`).
- Lentos = `tl.105` y `tl.110` (frames de 119 y 104 ms); fluidos = las otras 32 capturas.
- Es diag, con otra configuración (sin `PAGES=0`), así que los números absolutos están inflados. Sirve por la forma.

| Span en el lane (ms/frame) | Lentos | Fluidos (media) | Tipo |
|---|---:|---:|---|
| **Total de los envíos** | **43,4** (40,2 / 46,6) | **12,0** | incl. |
| `submit: the lists' steps`, **sin sub-span** | **20,0** (12,1 / 28,0) | 1,3 | excl. |
| `submit: refreshes` (`refresh_front`) | **11,9** | 1,5 | incl. |
| ↳ `a texture's refresh` en el propio lane (106 vs 22 por frame; el resto en `victory-wide-*`, cpu=4) | 10,3 | 0,6 | excl. |
| `waiting for landings: lists in the air` (256) | 2,3 | **5,2** | incl. |
| `submit: waiting for the heaps' records` | 3,6 (7,1 / 0,0) | 0,3 | incl. |
| `submit: the sweep` | 1,8 (0 / 3,5) | 0,2 | incl. |
| `submit: noting what is in the air` | 1,4 | 1,0 | incl. |
| `submit: sending` (`ExecuteCommandLists` + `Signal`) | 0,6 | 0,5 | incl. |
| `submit: waiting for flights it reads from` | 0,4 | 0,5 | incl. |
| `landed lists reset and given back` | 0,0 | 0,2 | incl. |
| write-watch (`asking the write watch`) | 0,1 | 0,1 | incl. |

**Hallazgo:** en los lentos, **"los pasos de las listas" tienen 12–28 ms/frame sin ningún span adentro** [M].
- Son 25 tramos de > 3 ms, uno de **82,7 ms** en `tl.110`, en un solo envío.
- No hay `wait` (WaitOnAddress) del lane dentro de esos tramos.
- 109 ms de huecos ≥ 1 ms (de 322) terminan justo cuando termina un refresco de `uploads ahead`.
- **[I]** Puede ser CPU no instrumentada (`finish_refresh`, el armado de preludios con ~90–180 subidas/frame, `Placed::prepare`, cientos de pasos de copia, la contabilidad por paso) o esperas de locks no instrumentados. Candidatos de lock: `Staging::last` en `note_held` (`texture.rs:1838`, sin `waited()`), contra los hilos `ahead` que destilan esa misma textura; y `self.states`/`twins` en `prelude`.
- En release esto cae en "resto sin contador" (4,5–4,7 ms en pesados). **No se puede repartir sin un contador** (§4).

## 3. Candidatos

### C1. Destilado de las subidas de la pasada en el lane (≈ 5–7 ms/frame en pesados) [M + I]
- **Qué es:** `copy_ms + texture_ms` = 5,1–6,6 ms en pesados contra 1,2 en livianos. Es la parte más correlacionada con el frame (+0,70 / +0,79 por MB).
- Para cada subida que la pasada puso en un **staging nuevo** (`stage`), el lane lee de nuevo la memoria del título y la destila (`refresh_alone`, entera) al enviar.
- En los `remapped`, la pasada **ya leyó** esa misma memoria para `compare_source` (4,3–5,0 MB/frame de `cmp_mb`). Hay doble lectura.
- **Propuesta, sin pérdida de calidad: destilar por adelantado al poner en staging** (`VICTORY_STAGE_AHEAD=1`, apagado por defecto).
  1. Cuando la pasada pone una re-subida en staging (`remapped`/`content`/`relook`, o `view` que `ahead` rechazó), encola **solo el destilado** en los hilos `uploads ahead`, hacia ese staging nuevo. Eso es seguro: ninguna subida en vuelo lo lee [L, §5.2 de `STRUCTURAL.md`: `stage` → staging nuevo].
     - La copia a la textura host sigue en el preludio del envío, en el mismo orden que hoy.
  2. El staging guarda con qué estado de la memoria se llenó: generación de escritura (watch/guardas) y generación de mapeo (`CopyPageMappings`).
  3. Al enviar, `refresh_or_defer` → si el pre-destilado terminó y no hubo escritura ni re-mapeo desde entonces (la misma pregunta que hoy decide si es `nothing_new`), **no se lee ni se destila**.
     - Si no terminó, el lane lo hace él mismo, igual que hoy: no espera al hilo.
     - Si hubo escritura o re-mapeo, se re-destila, igual que hoy.
- **Por qué no pierde calidad:** los bytes subidos son los mismos que hoy. Toda escritura posterior al pre-destilado la detectan los mismos avisos que hoy marcan la textura para subir; ante la duda, el lane re-destila.
- **Riesgo principal:** que el pre-destilado no llegue a tiempo. La pasada corre en el primer `bind` y el envío llega unos ms después; `ahead` tarda 30 ms de media entre pedido y listo [M, línea `textures uploaded ahead`]. Si no llega, no se gana nada, pero tampoco se pierde.
- **Ganancia esperada [I]:** hasta 4–6 ms/frame del lane en pesados (~0,35 ms/MB × 12–18 MB). Además saca la doble lectura de los `remapped`.
- **Experimento mínimo:** primero el contador de §4, en particular `stage_to_send_ms` y `tex_refresh_ms` por motivo.
  - Si en los pesados el p50 de `stage_to_send_ms` es ≥ 5 ms y ≥ 60 % de los MB de `tex_refresh` vienen de `stage`, construirlo.
  - A/B con `VICTORY_STAGE_AHEAD=1`. Criterio: `copy_ms + texture_ms` en pesados −50 %, `worked_send` −3 ms, `stage_ahead_hit` ≥ 60 %, `texture_late written_to_shown` igual.
- **Alternativa barata para medir el techo:** `wide_threads()` está fijo en 3 hilos con 12 núcleos (`shadow.rs:240`, `n/4`). Con una variable `VICTORY_WIDE_THREADS=5` se ve cuánto del refresco del lane es paralelizable. No cambia la calidad, pero compite por CPU con la pasada.

### C2. "Resto sin contador" de preparar, incluidos los pasos sin span (4,5–4,7 ms en pesados; 12–28 ms/frame en las capturas diag lentas) [M + I]
- **Qué es:** el tiempo de `run_deferred` y `prelude` que no es copia ni refresco medido, más la espera de los records de los heaps (`drop(heaps_synced)`: 7,1 ms/frame en `tl.105`).
- **Propuesta:** primero el contador de §4, que es lo único que decide cuál de estas va. Después, según lo que mida:
  - **(a) Si son esperas de lock contra `ahead`** (`note_held`/`last`): leer `hash`/`print` sin el lock de `last` (copiarlos a atómicos al terminar el refresco), o `try_lock`, y si está ocupado diferir `note_held` al aterrizaje. Sin cambio de contenido.
  - **(b) Si es el armado de preludios** (barreras + `CopyTextureRegion` por sub-recurso, con 90–180 subidas por frame): grabar el preludio de cada lista en los hilos `wide` en paralelo. Son independientes por lista; el orden de envío no cambia. O juntar las barreras en una sola llamada. Sin cambio de contenido.
  - **(c) Si es la espera de los records de los heaps:** pedir `begin_sync_heaps` antes, al encolar el envío en vez de al prepararlo. Sería la marca de `port_journal` que ya existe (`needed()`); habría que ver por qué en `tl.105` no alcanzó.
- **Experimento mínimo:** una corrida release con el contador y `VICTORY_QUEUE_STATS=1`, en la misma ruta que `m-p0h2`. Basta con que alguna de (a), (b) o (c) explique ≥ 2 ms/frame en pesados para tener el siguiente cambio.

### C3. Espera de "256 listas en el aire" (6,4–7,9 ms/frame, pesados y livianos) [M]: **no es costo de CPU**
- Son ~200 listas del título por frame (`queue stats`: 190–195 directas + 7–10 de cómputo), así que el tope de 256 deja al lane ~1,3 frames por delante de la GPU.
- En livianos la GPU está ocupada el 98 %: esperar ahí no le cuesta nada al frame.
- En pesados no correlaciona con el frame (−0,06). Pero la GPU queda parada 7,5–12,6 ms/frame, 2,4–3,8 de ellos con trabajo atrasado en el lane. **[I]** Es un patrón a ráfagas: el lane espera a la GPU y después la GPU espera al lane mientras prepara.
- **Propuesta (experimento, prioridad baja):** `VICTORY_LATE_MOST=<n>` en lugar de la constante `LATE_MOST` (`host.rs:2595`), con 384 y 512.
  - No cambia el contenido; solo deja que el lane prepare más adelante.
  - **Riesgo conocido:** la corrida 45 se quedó sin slots dinámicos de descriptores con todas las listas de un frame retenidas. Vigilar warnings de slots y memoria de comandos.
  - **Criterio:** en pesados, `idle_behind_us_ms` −1 ms y `frame_ms` −2 ms, sin warnings. En livianos solo debería subir la latencia (sin cambio de fps).
- **Para leer `worked_send` de acá en más:** restarle `land.most_ms`. El trabajo propio del lane es **~12–13 ms/frame en pesados y ~4,5 en livianos**, no 18–25 y 13–14.

## 4. Contador nuevo barato (para implementar con el juego cerrado)
`stats: send`, solo con `VICTORY_QUEUE_STATS=1` y en release, en ms/frame del lane.
- **Cómo:** con `Instant::now()` en cada `stage.next(...)` de `submit`, que ya marca las transiciones para el timeline. Un arreglo de `AtomicU64` indexado por etapa, y unos pocos timers dentro de `run_deferred`/`prelude`.
- **Costo:** ~25 timers por envío × ~35 envíos por frame ≈ 1.000 `Instant::now` por frame, menos de 0,05 ms.

```
stats: send lock_ms flights_ms sweep_ms ask_ms front_tex_ms front_buf_ms
            steps_copy_ms steps_fill_ms steps_tex_ms steps_placed_ms steps_run_ms steps_misc_ms
            finish_ms prelude_ms last_flush_ms card_ms heaps_ms waiting_ms execute_ms noting_ms
            land_most_ms land_other_ms reset_ms
            steps=… copies=… refreshes=… uploads=… first_uploads=… lock_wait_ms=…
            tex_refresh_mb_stage=… tex_refresh_mb_other=… stage_to_send_ms_p50=… stage_to_send_ms_p90=…
```
- **`steps_*`:** el `us` que hoy se suma para `copy_ms`, partido por tipo de paso (`Copy`/`Fill`/`Placed`/`Run`/`Texture`/`Refresh`). `steps_misc_ms` es el total de `run_deferred` menos los anteriores.
- **`finish_ms`:** el bucle de `finish_refresh` (`host.rs:6940`). **`prelude_ms`:** `list.prelude(..)`.
- **`lock_wait_ms`:** envolver con `waited(0, ..)` el lock de `last` en `note_held` (`texture.rs:1838`) y los de `states`/`twins` de `prelude`. `REFRESH_WAITS[0]` ya existe para eso.
- **`front_tex_ms`/`front_buf_ms`:** en `refresh_front`/`flush`, separar el tiempo de pared de `due` (texturas) del de `spans` (copias de buffers). Con un hilo basta poner un timer en cada rama de `wide_each`, sumado aparte del tiempo de pared.
- **`stage_to_send_ms`:** un `Instant` en el `Staging` cuando lo crea `stage`, leído en `finish_refresh`. Histograma en tramos 0–2/2–5/5–10/10–20/>20 ms. Es la condición de C1.
- **`tex_refresh_mb_stage`/`_other`:** bytes de `refresh_read` en el lane, según si el staging vino de la pasada (`stage`) o de otro lado (tabla, `relook`, etc.).

**Validación del contador:**
- la suma de `lock … reset` debe dar `worked_send_ms` ± 0,5 ms;
- `steps_copy + steps_fill + last_flush + front_*` debe dar `copy_ms` ± 0,5;
- `land_most_ms` debe dar el "256 lists in the air (… ms)" de hoy.

## 5. Orden sugerido
1. **El contador de §4.** Una corrida con la config de `m-p0h2` y `VICTORY_QUEUE_STATS=1`; misma ruta. No toca `victory-shader`, así que no hay re-warm.
2. **C1** si se cumple su condición. Es el candidato más grande y más correlacionado con el frame.
3. **C2** según lo que el contador muestre: (a), (b) o (c).
4. **C3**, solo como experimento de un switch; no se espera mucho.
