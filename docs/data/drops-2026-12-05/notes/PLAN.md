# Plan de medición: esperas `Ask::Value` del lane y GPU que se turna con el lane

Repo: `/home/emilianolx/victorylinux/.scratch/victory-xmem`, rama `sync-upstream`
(HEAD `af62ae4`, 2026-12-04). Rutas de código relativas a
`crates/victory-gpu/src/` salvo que se indique otra cosa. Todo lo que sigue
sale de leer el código y los logs de las corridas del 4/12. No compilé, no
edité código y no lancé el juego.

---

## 0. Antes de medir: lo que ya dicen el código y los logs release

Hay que tenerlo en cuenta porque cambia qué hipótesis vale la pena medir.

**0.1 Cuándo cuenta `value_ms`.** `value_ms` sale de `STOOD[1]`
(`queue/behind.rs:839-880`, publicado en `:1173-1207`). `standing()` se llama
solo cuando **ninguna** cabeza de cola del lane está lista
(`behind.rs:381-388`). Además, la clase se toma de la cabeza **más vieja**
(`heads[0]`), aunque lo que realmente traba sea otra cosa. `stood()` se llama
apenas sale **cualquier** entrada (`:403`), no cuando se cumple el valor.
Entonces `value_ms` es "el lane sin nada que pueda mandar, y lo más viejo de
la fila es una espera de valor". Una cabeza de otra cola todavía en
traducción (`Ask::Lists`, `:568`, `:651`, `:389-391`) también cae en
`value_ms` si la cabeza más vieja es una espera de valor.

**0.2 Una espera de valor no espera a la GPU para salir, salvo un caso.**
`Job::met` → `queue::value_met` (`queue.rs:82-84`) = `wait.met() ||
host::late_met(wait)`. `late_met_known` (`host.rs:3355-3391`) da:
- `Some(true)` si un envío en vuelo tiene una escritura bottom-of-pipe que
  cumple el valor. La parte de atrás sale **ya**, detrás de ese envío en la
  única cola FIFO del host (`host.rs:3324-3327`, `:3339-3345`).
- `Some(false)` si nada en vuelo escribe esa dirección. El lane queda parado
  y vuelve a mirar cada 1 ms (`behind.rs:305-314`), o antes si alguien llama
  `wake()`: `fence.rs:165`, `list/thin.rs:296`, `host.rs:3441`.
- `None` (escritura dudosa: shader, timestamp u otro ancho) →
  `settle_now(WHY_VALUE)` (`host.rs:3346-3352`, `:3395-3401`). Ahí el lane
  espera a que aterrice **todo** lo que está en vuelo (`host.rs:4492-4494`).

**0.3 Lo que muestran los logs release del 4/12**
(`local/run/play-20261204-17*.log`, `-18*.log`). Línea de
`host.rs:3583-3605`:
- "a wait for a memory value … (X ms)": **0,0 ms en todas las líneas de las
  9 corridas**. El caso `settle_now(WHY_VALUE)` no ocurre.
- "N waits for memory values met by a flight's bottom-of-pipe write":
  18–30 por frame en juego. Esos no paran al lane.
- "256 lists in the air" (`WHY_MOST`, `host.rs:4396-4398`): hasta
  **9–15 ms por frame**. Esto sí es el lane esperando a la GPU, pero ocurre
  dentro de `go()` y cae en `worked_send_ms`, no en `value_ms`.
- Aristas `VICTORY_QUEUE_STATS` (`queuestats.rs:171-176`), por frame:
  `d<-c ≈ 9–12`, `c<-d ≈ 10–13`, `d<-cpu 1`. Es un ping-pong entre la cola
  directa y la de cómputo del título, más una espera por frame sobre un valor
  que no escribe ninguna escritura GPU nuestra registrada (CPU o
  desconocido).
- `stats: sender` en los segundos más cargados (`busy_ms` 19–31):
  `unmet_waits=0` y `title_present_ms≈0`. El hilo del título **no** queda
  esperando en el present a que el lane mande el frame anterior
  (`behind.rs:1138-1152`, `FRAMES_MOST=1`).

**Inferencia (a verificar, no es conclusión).** El tiempo de `value_ms`
parece ser el lane sin nada que mandar porque el envío que escribe el valor
**todavía no está en vuelo**. Puede ser que el título no lo mandó aún (su
CPU, o el título esperando un fence o un valor de trabajo anterior), que
está en el lane pero sin traducir (`Ask::Lists`), o que está detrás de otra
espera en su propia cola. Esperar directamente a que la GPU termine al
escritor no explica `value_ms` (0.2). La GPU puede pesar de forma indirecta
(el título espera un fence antes de mandar al escritor) y por `WHY_MOST`.
La medición tiene que separar estos casos.

---

## 1. ¿Qué registra hoy `VICTORY_TIMELINE`, y qué falta?

### 1.1 Lo que sí registra

| Qué | Dónde se registra | Cómo sale |
|---|---|---|
| Spans propios. En el lane (`victory-submit`): `"the line: a submission"`, `"…submissions joined"`, `"…a wait that is met"`, etc. | `behind.rs:741-747` (en `Job::go`) | Chrome; resumen "spans … per frame" (`timeline/report.rs:737-760`) |
| Etapas de preparación de un envío: `"submit: the submission lock"`, `"…waiting for flights it reads from"`, `"…the sweep"`, `"…asking the write watch"`, `"…refreshes"`, `"…the lists' steps"`, `"…copies in the card's memory"`, `"…waiting for the heaps' records"`, `"…sending"`, `"…noting what is in the air"` | `host.rs:4563-4780` | ídem |
| Esperas de aterrizaje, con motivo: `"waiting for landings: a memory value"`, `"…lists in the air"`, etc. | `host.rs:3477-3484` | ídem |
| Esperas de cualquier hilo (≥2 µs; pila si ≥50 µs) con el objeto y **quién la despertó**. Los `Condvar`/`Mutex` de std son `WaitOnAddress`/`WakeByAddress*`, así que la espera del lane en `wait_timeout` aparece | `timeline/hooks.rs:52-66, 159-169`; `timeline/record.rs:287-308`; `Trace::waker` `report.rs:363-372` | Chrome (flechas "woke"); resumen "waits of 50 us or more … ended by" (`report.rs:762-802`) |
| Esperas de la CPU sobre la GPU, marcadas con el fence del host: el relay (`host.rs:3553-3561`) y los envíos síncronos (`host.rs:4834`) | `record.rs:266-285` (`card_wait`) | La cadena sigue hasta la placa (`report.rs:457-466`, `:501-539`) |
| Cada envío al driver: `Kind::Sent` con t0 (antes de `ExecuteCommandLists`, `host.rs:4731`), t1 (después de `Signal`) y el valor del fence del host | `host.rs:4775`, `:4829`; `record.rs:318-331` | `Run{fence,t0,t1,thread,on}` (`report.rs:335-349`) |
| Sellos de GPU por envío: inicio y fin en la placa, pasados a ticks de QPC con la calibración. Hasta **1024 envíos por captura** | `host/stamps.rs:13, 49-111`; listas al frente y al final del envío (`host.rs:4723-4729`) | Chrome: pista "the card", "submission N" (`report.rs:933-942`); resumen "the card, per frame: running / idle, by what the chain to the next submission was" (`report.rs:646-685`) |
| Valores escritos al aterrizar (`"written when its list had run"`, dirección y valor, en el hilo del relay) y fences puestos (`"a fence set"`) | `queue.rs:364` (llamado desde `host.rs:4266-4267`); `fence.rs:105, 130` | Solo Chrome (`report.rs:878-884`); el resumen los ignora (`report.rs:351`) |
| Sondeos del título a un fence (`GetCompletedValue` repetido ≥100 µs) | `fence.rs:92`; `record.rs:342-364` | Chrome |
| Muestras cada 250 µs de dónde están los hilos del título que envían o presentan | `record.rs:390-476` | Chrome (`cat:"sample"`) |
| Cadena por frame desde el present hacia atrás, a través de quién despertó a quién y de la placa | `report.rs:437-495, 598-644` | `.txt` |

### 1.2 Lo que **no** registra (y hace falta para (a)–(d))

1. **La espera de valor como evento.** No existe nada con dirección,
   referencia, comparación ni cola. Lo que se ve son muchas esperas
   `WaitOnAddress` de ≤1 ms del lane sobre su condvar `work`
   (`behind.rs:307-310`). Con eso no se distingue "parado en un valor" de
   "parado en una traducción" ni de "fila vacía".
2. **Cómo se cumplió.** Falta saber si fue por memoria (CPU o aterrizaje),
   por la escritura conocida de un envío en vuelo (`late_met_known` →
   `Some(true)`), tomada junto a otro envío (`take_along`, `behind.rs:678-685`)
   o forzada en un present (`:381-401`). Y en el caso del envío en vuelo,
   **cuál** es (su fence).
3. **Qué salió al terminar la parada.** Falta el número de entrada, su cola y
   su tipo (`behind.rs:403`).
4. **El vínculo entre las entradas del lane y los envíos al driver.** `Sent`
   tiene el fence del host pero no la entrada del lane, la cola del título,
   la cantidad de listas ni la cantidad de partes juntadas
   (`Job::Joined`, `behind.rs:529-538`, `:663-731`).
5. **Cuándo entró al lane cada envío del título y cuándo terminó su
   traducción.** El span `"the title's ExecuteCommandLists"` (`queue.rs:172`)
   no lleva el número de entrada. El momento en que `Job::Lists` se despliega
   (`behind.rs:425-440`) no se registra.
6. **Quién escribe cada dirección al mandar el envío.** Las escrituras
   bottom-of-pipe de un envío (`Late::Write`, `host.rs:4385-4389`) no se
   registran con su fence. El `Told` de aterrizaje tiene dirección y valor,
   pero no fence (`queue.rs:364`).
7. **Escrituras del título hechas por la CPU** sobre la dirección esperada.
   No se ven. A lo sumo se ve el primer momento en que el lane las encuentra
   cumplidas (con ±1 ms de margen por el sondeo).
8. **El tiempo de vkd3d/RADV/kernel** entre `ExecuteCommandLists` y el inicio
   en la placa. Solo aparece en la cadena como el bloque "sent, the card not
   started yet" (`report.rs:532-536`), sin desglose. Opcional:
   `VKD3D_QUEUE_PROFILE` (ver §2.4).
9. **Tiempos de GPU por parte** dentro de un envío juntado. Hay un solo par
   de sellos por envío (`host.rs:4725-4728`).

Aplicado a cada pregunta:
- **(a) qué envío la libera:** no se puede hoy (faltan 1, 2, 3 y 6).
- **(b) envío al driver contra inicio/fin en la GPU:** sí, por envío (`Sent`
  + sellos), **una vez identificado el envío**.
- **(c) cuánta GPU tenía y qué iba antes:** la duración en la placa y los
  envíos anteriores sí (cola única, `report.rs:501-539`). Su contenido
  (listas, partes, cola del título) no (falta 4).
- **(d) si lo juntamos o retuvimos:** no (faltan 4 y 5). Además, con
  `take_along` no hay forma de mandar las partes por separado para comparar
  (ver `VICTORY_JOINS` en §4).

---

## 2. El build diag

### 2.1 Cómo se configura

- `PROFILE=diag ./build.sh` → `cargo build --locked --profile diag
  --features diagnostics -p victory` (`build.sh:24-28`, `:47-48`).
- `Cargo.toml:77-83`: `[profile.diag]` hereda de `release` pero con
  `lto = false` y `codegen-units = 16`. Release usa `lto = "thin"`,
  `codegen-units = 1` y `debug = "line-tables-only"`, y diag lo hereda, así
  que hay PDB y nombres en las pilas del timeline.
- Features: `apps/victory/Cargo.toml:30-34` → `victory-core`, `victory-hle`,
  `victory-loader` y `victory-shader` con `diagnostics`. `victory-hle` activa
  `victory-gpu/diagnostics` (`crates/victory-hle/Cargo.toml:55-56`).

### 2.2 Dónde queda el exe y cómo se lanza

- `$root/target/x86_64-pc-windows-msvc/diag/victory.exe`, con
  `$root = /home/emilianolx/victorylinux/.scratch/victory-xmem`
  (`CARGO_TARGET_DIR` por defecto `$root/target`, `build.sh:15`).
  - **Ojo:** el que existe hoy es del **1/12 02:38**. Es más viejo que HEAD y
    que el release (4/12 17:59), así que hay que recompilarlo.
- `run.sh` usa `EXE=` (`run.sh:45-52`). Si no se da, toma el release cuando
  existe; el diag solo si no hay release. Por eso **hay que pasar `EXE=`**.
- `run.sh:64` **borra todas las `VICTORY_*` del entorno**. Por eso
  `VICTORY_TIMELINE` y `VICTORY_QUEUE_STATS` van **como argumentos**
  (`run.sh:168` exporta cada `VAR=valor`). Otra opción es `run.conf`, pero ahí
  quedan fijas para las corridas siguientes. `EXE` no empieza con `VICTORY_`
  y sobrevive.
- La ruta del archivo la usa el proceso Windows: conviene una ruta `Z:`
  (`env.sh:45`, `win()`). El directorio tiene que existir, porque
  `std::fs::write` no lo crea (`report.rs:978-982`).

### 2.3 ¿Cambia la traducción de shaders o el hash de la caché de pipelines?

**No**, mientras no se toque `crates/victory-shader/src` ni se pongan
variables de diagnóstico de shaders:
- Clave de traducción (`shader_cache.rs:67-130`): versión del traductor,
  `FORMAT`, `loop_limit()` y una lista de `VICTORY_*` de shaders. Según el
  comentario de `:68-71`, el ejecutable **no** entra. `loop_limit()` en diag
  solo cambia con `VICTORY_SHADER_LOOP_LIMIT`
  (`victory-shader/src/emit/mod.rs:192-201`).
- Huella del traductor: el hash del **código fuente** de
  `victory-shader/src` (`victory-shader/build.rs:1-4`;
  `emit/mod.rs:316`, `SOURCE = env!("VICTORY_SHADER_SOURCE_HASH")`). Es el
  mismo fuente con o sin feature.
- Huella de los pipelines preparados (`pipeline/known.rs:591-611`): esa
  traducción, el driver, `SOURCE`, el adaptador, `native_id`, el ABI y
  `ray_probe::enabled()`. Este último en diag es `true` solo con
  `VICTORY_CAPTURE_RAY_INTERSECTIONS` (`emit/ray_probe.rs:7-16`). Los probes
  `VICTORY_LOOP_PROBE` y `VICTORY_FAULT_TAGS` también dependen de su
  variable.
- Las cachés de vkd3d y Mesa (`env.sh`: `$state/vkd3d-cache`,
  `$state/mesa-cache`) dependen del driver y del SPIR-V, no del exe. Diag y
  release comparten `$state = $root/local`.
- El "warm" es un proceso hijo bloqueante con el mismo exe
  (`pipeline/prepared.rs:349-361`, llamado en `apps/victory/src/run.rs:146-149`).
  Si la huella coincide, solo verifica y no recompila los ~94.000 pipelines.

**Para confirmarlo al lanzar:** el arranque tiene que tardar lo mismo que con
release. Si el log habla de entradas viejas del traductor
(`shader_cache.rs:62-69, 648-662`) o el warm se queda minutos compilando,
cortar la corrida.

**Condición:** el exe diag tiene que salir de un commit cuyo
`crates/victory-shader/src` sea idéntico al del release que llenó la caché.
Cambiar `victory-gpu` (la instrumentación de §4) no afecta la caché.

### 2.4 Costo de rendimiento

- **No encontré ningún número medido** del costo del build diag en
  `docs/profiling-2026-12-02.md`, `docs/DIAGNOSTICS.md` ni `README.md`.
  `docs/DIAGNOSTICS.md:66-69` solo dice que los tiempos de frame se miden con
  instrumentación apagada y la atribución en una corrida diag aparte.
- Costos estructurales, leídos en el código:
  - Sin LTO y con 16 codegen units el código es más lento. La magnitud no
    está medida.
  - Contadores que diag tiene siempre activos: `ValueWait::met` lee el reloj
    dos veces por consulta (`list.rs:2286-2297`); `Split` y `copystat` en
    `submit` (`host.rs:4555-4572…`); `blame` con mutex en cada
    `relay_wait` (`host.rs:3494-3495`); `wide_write` hace un `HashMap` con
    mutex por cada draw que declara escribir ≥1 MB (`host.rs:2886-2913`);
    `capture::op` (`behind.rs:762-781`).
  - Los logs debug/trace se compilan pero se filtran en runtime
    (`victory-core/src/logging.rs:13-18`).
- Con `VICTORY_TIMELINE` definido, durante **toda** la corrida las
  importaciones de espera y bloqueo del título y las nuestras pasan por
  envoltorios. Fuera de la ventana de captura cuestan una carga y un salto
  (`hooks.rs:1-4, 37-40`).
- **Durante cada captura:**
  - un hilo `victory-sample` **gira un núcleo entero** y suspende hasta 4
    hilos del título 4.000 veces por segundo (`record.rs:390-471`). Esto
    distorsiona el tiempo de CPU del título, que es justo una de las
    hipótesis;
  - se agregan 2 listas de sellos por envío (`host.rs:4725-4728`);
  - los buffers son de 1 M eventos y 64 K pilas (≈70 MB, una sola vez,
    `record.rs:62-63, 650-661`).
- **Al escribir:** un hilo aparte espera 250 ms, carga `dbghelp`, resuelve
  símbolos y escribe JSON y `.txt` (`record.rs:623-640`,
  `report.rs:101-155, 963-991`). Consume CPU mientras el juego sigue y puede
  tardar segundos. Mientras escribe no empieza otra captura (`record.rs:578`).
- Complemento sin código para (b): `VKD3D_QUEUE_PROFILE=<ruta>` y
  `VKD3D_QUEUE_PROFILE_ABSOLUTE=1`. Según `runs/rgp-caps/SEMAPHORES.md:237`,
  da el tiempo de `vkQueueSubmit2` por envío. **No verifiqué** que el
  vkd3d de `deps` lo tenga compilado, ni que su reloj absoluto coincida con
  QPC bajo Wine.

**Recomendación.** Correr primero una fase de calibración: diag con
`VICTORY_QUEUE_STATS=1`, sin timeline, en la misma escena que release.
Comparar `frame`, `lane_stood value_ms`, `worked_*_ms` y "lists in the air".
Si en diag los segundos lentos no se reproducen (frame y `value_ms` dentro
de ±20 % de release), lo que mida el timeline no representa el problema.

---

## 3. `VICTORY_TIMELINE=<s>[+<s>..],<frames>,<archivo>`

### 3.1 Formato y límites

- Parser: `record.rs:499-513`, con tests en `:741-753`. Se separa en 3 partes
  por las **dos primeras** comas (el archivo puede tener comas). Los
  segundos son `f64` separados por `+`. Si el formato no calza, todo el texto
  se toma como archivo y se usan `VICTORY_TIMELINE_AT` (60 por defecto) y
  `VICTORY_TIMELINE_FRAMES` (3 por defecto) (`record.rs:515-543`).
- `frames` se limita a **1..60** (`record.rs:538`). No hay límite para la
  cantidad de tiempos.
- **Origen del tiempo:** `asked.started = Instant::now()` la primera vez que
  se llama `asked()` (`record.rs:517-541`). Eso pasa al enlazar la **primera
  importación del título**: `victory-hle/src/host.rs:92-95` →
  `timeline::import` → `arm()` → `wanted()` (`hooks.rs:225-232, 261-263`),
  durante `bind_imports` (`apps/victory/src/run.rs:314-317`). Es **después**
  del warm de pipelines, que es bloqueante (`run.rs:147-149`), y **antes** de
  intros y menús. No cuenta desde el arranque del proceso ni desde el primer
  present. En el log, la línea `"the timeline's wrappers are in
  (VICTORY_TIMELINE)"` (`hooks.rs:239`) sale en ese instante y sirve de cero.
- Mecánica (`record.rs:562-641`). En cada present del título
  (`queue.rs:515`), si pasó el tiempo i-ésimo:
  1. primer present: se preparan los buffers y los sellos;
  2. siguiente: empieza la grabación;
  3. graba `frames` presents más;
  4. escribe en otro hilo.

  Las capturas son **secuenciales**. Si una escritura tarda más que el
  intervalo, las siguientes se corren pero no se pierden. **El nombre del
  archivo lleva el segundo planificado, no el real** (`record.rs:612-621`):
  el inicio real está en la línea `"the timeline begins"` del log
  (`record.rs:592`).
- Archivos: con varios tiempos, `tl.json` → `tl.<s>.json` y `tl.<s>.txt`
  (`record.rs:612-621`, `report.rs:977`).
- Límites por captura:
  - 1.048.576 eventos; los perdidos se informan en `.txt`
    (`record.rs:62, 132-135`, `report.rs:974-976`);
  - 65.536 pilas;
  - **1024 envíos con sellos** (`stamps.rs:13`), que alcanzan para unos 20
    frames de 18–45 envíos;
  - el sampler es de 4 hilos (`record.rs:367`).
- `VICTORY_TIMELINE_CLOCK=1` calibra el reloj de la GPU contra una ventana
  QPC medida (`stamps.rs:113-140`) y lo informa si no coincide.

### 3.2 Cadena propuesta

El arresto empieza 20–60 s después de entrar al mundo, pero el cero está
antes de los menús. Por eso conviene cubrir de 40 a 400 s, cada 5 s, con
4 frames. Los frames lentos son de 60–100 ms, así que 4 frames son unos
0,3 s y dejan 3 intervalos con cadena.

```bash
mkdir -p /home/emilianolx/victorylinux/runs/value-waits
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
EXE=$PWD/target/x86_64-pc-windows-msvc/diag/victory.exe ./run.sh play \
  VICTORY_QUEUE_STATS=1 VICTORY_TIMELINE_CLOCK=1 \
  "VICTORY_TIMELINE=$(seq -s+ 40 5 400),4,Z:/home/emilianolx/victorylinux/runs/value-waits/tl.json"
```

- Son 73 capturas. El tamaño de cada una **no está medido**. Estimación
  gruesa: 5–30 MB de JSON. Revisar la primera (tamaño y `events`/`lost` de
  la línea `"the timeline is written"`) y cortar si pasa de unos 50 MB o si
  `lost > 0`. En ese caso bajar a 3 frames o espaciar a 10 s.
- Anotar a mano, o con un mensaje del log si hay alguno, el segundo
  (relativo al cero de 3.1) en que se entra al mundo y en que empieza el
  arresto. Así se eligen las capturas "lentas" y las "fluidas" con
  `stats: frame` del mismo segundo.
- Si la escritura tarda más de 5 s (comparar las líneas `begins` y
  `written`), las capturas se van corriendo. Vale igual, pero hay que usar
  el tiempo real.
- Alternativa más barata en archivos, si se implementa §4.6
  (`VICTORY_TIMELINE_SLOW`): `VICTORY_TIMELINE=60+120+180+240+300,4,…` con
  `VICTORY_TIMELINE_SLOW=45`. Cada tiempo significa "la primera ventana
  lenta después de ese segundo".

---

## 4. Spec mínimo de instrumentación (para otro agente)

**Reglas generales:**
- Todo bajo `#[cfg(feature = "diagnostics")]` y activo solo con
  `crate::timeline::on()`. Sin `VICTORY_TIMELINE` el comportamiento y el log
  no cambian.
- Los métodos nuevos del trait `Work` llevan cuerpo por defecto, para que
  los tests de `behind.rs:1211+` (`impl Work for T`) sigan compilando.
- No tocar `crates/victory-shader` (§2.3).

### 4.1 `timeline/record.rs`: dos campos y cinco tipos de evento

- `Kind` (`:11-37`): agregar
  ```rust
  /// The lane stood with nothing free to go, from t0 to t1: a = address (or fence) of
  /// the oldest head, b = its reference, c = what went then (entry number),
  /// d = (head kind) | (went kind) << 8 | (pending translations) << 16 | (forced) << 31.
  Stand,
  /// A memory-value wait went: a = address, b = reference, c = entry number,
  /// d = how (0 memory, 1 a flight's known write, 2 taken along, 3 forced) | fence << 8.
  Value,
  /// An entry was put in the lane (name "queued") or a part of it unfolded
  /// (name "unfolded"): a = number, b = queue, c = what (code), d = detail.
  Queued,
  /// The lane did entries a..=b (numbers) in one go: c = parts, d = lists.
  Go,
  /// A flight (fence c) writes b at a when it has run.
  Writes,
  ```
- `Event` (`:43-54`): agregar `pub(super) c: u64, pub(super) d: u64`. En
  `put_of` (`:119-155`), agregar el parámetro `(c, d): (u64, u64)` y
  llenarlos. `put` (`:114-116`) pasa `(0, 0)`. Agregar:
  ```rust
  pub(super) fn put4(kind: Kind, name: &'static str, t: (u64, u64), a: u64, b: u64, c: u64, d: u64) {
      put_of_cd(thread(), kind, name, t, a, b, 0, (c, d));
  }
  ```
  (o cambiar la firma de `put_of`; sus únicas llamadas están en
  `record.rs`).
- Funciones públicas nuevas, con el mismo patrón que `told` (`:333-340`),
  todas `if !on() { return; }`:
  ```rust
  pub(crate) fn queued(name: &'static str, number: u64, queue: u64, code: u64, detail: u64)
      { let t = ticks(); put4(Kind::Queued, name, (t, t), number, queue, code, detail); }
  pub(crate) fn stand(t0: u64, head: (u64, u64, u64), went: (u64, u64), pending: u64, forced: bool)
      { put4(Kind::Stand, "the lane stood", (t0, ticks()), head.1, head.2, went.0,
             head.0 | went.1 << 8 | pending.min(0x7fff) << 16 | u64::from(forced) << 31); }
  pub(crate) fn value_went(number: u64, address: u64, reference: u64, how: u64, fence: u64)
      { let t = ticks(); put4(Kind::Value, "a value wait went", (t, t), address, reference, number, how | fence << 8); }
  pub(crate) fn lane_go(t0: u64, first: u64, last: u64, parts: u64, lists: u64)
      { put4(Kind::Go, "the lane: one go", (t0, ticks()), first, last, parts, lists); }
  pub(crate) fn flight_writes(fence: u64, at: u64, value: u64)
      { let t = ticks(); put4(Kind::Writes, "a flight writes", (t, t), at, value, fence, 0); }
  ```
  `sent` (`:320-331`) recibe `lists: usize, calls: usize` y los guarda en
  `c` y `d`.
- `timeline.rs:32-35`: reexportar `queued, stand, value_went, lane_go,
  flight_writes`.

### 4.2 `list.rs`: accesos de `ValueWait` (`:2262-2337`)

```rust
#[cfg(feature = "diagnostics")]
pub(crate) fn reference(&self) -> u64 { self.reference }
#[cfg(feature = "diagnostics")]
pub(crate) fn comparison(&self) -> u32 { self.comparison }
```

### 4.3 `queue/behind.rs`

1. **Trait `Work` (`:56-124`).** Agregar, con cuerpo por defecto:
   ```rust
   /// For the timeline: what it is (code) and a detail (an address).
   fn traced(&self) -> (u64, u64) { (0, 0) }
   /// For the timeline: the reference of a value wait.
   fn ask_detail(_: &Self::Ask) -> u64 { 0 }
   /// For the timeline, just before it goes as entry `number`.
   fn going(&self, _number: u64, _forced: bool) {}
   ```
   En `impl Work for Job` (`:561-831`):
   - `traced`: `Lists=1, Wait=2 (detail fence), Value=3 (detail address),
     Run=4, Joined=5, Signal=6, Map=7, Present=8`.
   - `ask_kind` (`:636-642`): devolver `Ask::Value(w) => (1, w.place().0)`.
     Es inocuo: `STOOD_AT` solo usa el clase 0 (`:873-879`).
   - `ask_detail`: `Ask::Value(w) => w.reference()`,
     `Ask::Wait(_, v) => v`.
   - `going`, para `Job::Value(w)`:
     ```rust
     let (how, fence) = if w.met() { (0, 0) }
         else if let Some(f) = crate::host::late_met_fence(w) { (1, f) }
         else { (3, 0) };
     crate::timeline::value_went(number, w.place().0 as u64, w.reference(), if forced { 3 } else { how }, fence);
     ```
2. **`Lane::put` (`:199-210`).** Después de asignar `number`:
   ```rust
   #[cfg(feature = "diagnostics")]
   { let (code, detail) = what.traced(); crate::timeline::queued("queued", number, queue as u64, code, detail); }
   ```
3. **`Lane::unfold` (`:334-355`).** Dentro del `for`, por cada parte:
   `queued("unfolded", number, queue, code, detail)`. Para `Value`, el
   detalle es la dirección.
4. **`step` (`:359-513`).**
   - Estado del episodio en un `thread_local!` diag (solo el hilo del lane
     llama a `step`, `:358`):
     `STAND: Cell<Option<(u64 t0, u64 kind, u64 a, u64 b, u64 pending)>>`.
   - Al lado de `standing(...)` (`:388`), si `on()` y no hay episodio:
     `kind, a = W::ask_kind(heads[0].ask)`, `b = W::ask_detail(...)`,
     `pending = heads.iter().filter(|h| h.2.as_ref().is_some_and(|k| W::ask_kind(k).0 == 2)).count()`.
     Guardar con `t0 = ticks()`.
   - Al lado de `stood()` (`:403`): si hay episodio, tomar
     `went_kind = W::ask_kind` de la cabeza con `number`, o 8 si
     `shows`/3 si no tiene ask, y llamar
     `crate::timeline::stand(t0, (kind, a, b), (number, went_kind), pending, forced)`.
   - En el bucle de `take_along` (`:443-495`): `last = last.max(number)` de
     cada entrada aceptada.
   - Antes de `entry.what.go(forced)` (`:501`):
     `entry.what.going(entry.number, forced); let t_go = ticks();`. Después:
     si `runs > 0`, `lane_go(t_go, entry.number, last, runs as u64, units as u64)`.
5. **`take_along`, rama `Job::Value` (`:678-685`).** Si se acepta, llamar
   `value_went(number?, addr, ref, 2, fence)`. El número no está a mano en
   `take_along`; usar 0. El `Go` que lo contiene lo ubica por tiempo. Como
   `fence`, usar `late_met_fence(wait)` si cumplió por eso; si cumplió por
   `will_meet` con las listas juntadas, usar `u64::MAX >> 8`, que significa
   "este mismo envío".
6. **Opcional para el criterio C (A/B).** En `take_along` (`:664`), cambiar
   `crate::host::JOINS` por `crate::host::joins()`, que lee
   `VICTORY_JOINS=<n>` una vez (con `n=1` no junta nada, `most < 2` en
   `:665`). El valor por defecto es `JOINS` (`host.rs:3090`). El switch no es
   diag-only, pero sin la variable no cambia nada.

### 4.4 `host.rs`

1. Junto a `late_met_known` (`:3355-3391`):
   ```rust
   /// For the timeline: the fence of the flight in the air whose bottom-of-pipe
   /// write meets `wait` (0: one being landed now).
   #[cfg(feature = "diagnostics")]
   pub(crate) fn late_met_fence(wait: &crate::list::ValueWait) -> Option<u64> {
       let (address, bytes) = wait.place();
       let meets = |at: usize, what: &crate::queue::Written, n: usize| matches!(what,
           crate::queue::Written::Value(v) if at == address && n >= bytes && wait.holds_for(*v));
       let line = line();
       if line.in_hand.iter().any(|(at, what, n)| meets(*at, what, *n)) { return Some(0); }
       let mut fence = 0;
       for item in &line.line {
           match item {
               Late::Run(flight) => fence = flight.fence,
               Late::Write(at, what, n) if meets(*at, what, *n) => return Some(fence),
               _ => {}
           }
       }
       None
   }
   ```
   Cada `Late::Write` va detrás de su `Late::Run` (`:4377-4389`, `:4427-4439`).
2. `send_late` (`:4356-4405`): antes de `items.extend(sent.writes…)`
   (`:4385`):
   ```rust
   #[cfg(feature = "diagnostics")]
   if crate::timeline::on() {
       for (at, what, _) in &sent.writes {
           if let crate::queue::Written::Value(v) = what { crate::timeline::flight_writes(*submitted, *at as u64, *v); }
       }
   }
   ```
   Hacer lo mismo en `execute_own` (`:4435-4439`).
3. `submit`: en las dos llamadas a `crate::timeline::sent` (`:4775`,
   `:4829`), pasar `runs.len()` y la cantidad de llamadas a
   `ExecuteCommandLists` (`cuts.len() + 1`, o 1 si fue `parts_in_one`).
   `cuts` se consume en `:4763`, así que hay que guardar el número antes.

### 4.5 `timeline/report.rs`

1. `Trace::new` (`:323-352`): el `match` es exhaustivo. Agregar
   `Kind::Stand | Kind::Value | Kind::Queued | Kind::Go | Kind::Writes => {}`
   junto a `Told | Poll | Sample` (`:351`), y en `Kind::Sent` nada más.
2. `chrome` (`:922-930`): en el brazo por defecto, agregar `"c":…,"d":…` a
   `args`.
3. `write` (`:963-991`): escribir además `file.with_extension("lane.tsv")`
   (→ `tl.60.lane.tsv`) con una fila por evento de tipo
   `Stand, Value, Queued, Go, Writes, Sent, Told, Frame`, más los `Span`
   cuyo nombre empiece con `"waiting for landings"`, `"submit: "` o
   `"the line: "`, y los `Wait` (≥0,05 ms) del hilo del lane. Columnas,
   separadas por tabulador:
   `kind name thread t0_us t1_us a b c d card_on0_us card_on1_us waker_thread`.
   - Tiempos en µs desde el primer `Frame` (`report.rs:545-547`).
   - `card_on*` solo para `Sent` (de `runs`).
   - `waker_thread` solo para `Wait` (`Trace::waker`).
   - Direcciones y valores en hex.
4. Test helper `event()` (`:997-1009`): agregar `c: 0, d: 0`.

### 4.6 Opcionales, en `timeline/record.rs::presented` (`:562-641`)

- `VICTORY_TIMELINE_SAMPLE=0`: no lanzar `victory-sample` (`:594-600`).
  Sirve para medir sin la suspensión de los hilos del título y comparar
  (§2.4).
- `VICTORY_TIMELINE_SLOW=<ms>`:
  - guardar los ticks del primer `frame()` en `Stage`;
  - al completar los frames (`:606-609`), si
    `(ticks()-first)/frames < umbral`, en el hilo de escritura hacer `end()`
    y `timeline_restart()` **sin** `report::write` y **sin** `made += 1`.

  Así se reintenta en el siguiente present hasta encontrar una ventana
  lenta. Advertencia: graba casi todo el tiempo, con el costo del sampler
  (usar junto con `SAMPLE=0`).

### 4.7 Prueba mínima del cambio

- `PKG=victory-gpu ./build.sh test --features diagnostics --lib timeline`.
  Debe pasar `report::tests::*` con el helper actualizado.
- Agregar un test en `behind.rs` con el `T` de tests: una espera que no se
  cumple, después se cumple; comprobar que con `record::begin()` sale un
  `Stand` con `c` igual al número que salió.

---

## 5. Criterio de interpretación (definido antes de medir)

### 5.1 Unidad de análisis y uniones

Por cada evento `Stand` con cabeza de tipo valor (`d & 0xff == 1`) y
duración ≥0,3 ms, en las capturas de segundos lentos y fluidos:

1. **Espera V:** dirección `a`, referencia `b`, cola. Es la entrada `Queued`
   "unfolded" de código 3 con detalle `a` y número cercano.
2. **Escritor W:**
   - el primer `Writes` con la misma dirección y un valor que cumple la
     espera (la comparación sale de los logs; si no, usar ≥/==), cuyo `Sent`
     tenga `t ≥ Stand.t0` o esté en vuelo;
   - si no existe y `Value.how == 0`, el escritor es **CPU/desconocido**.

   Para W se calculan:
   - `q`: `Queued` "queued" de la entrada que contiene a W. Se obtiene como
     el `Go` que encierra el `Sent` de W (mismo hilo, t0..t1), su número
     `a..=b` y el `Queued` de ese número;
   - `u`: `Queued` "unfolded", el fin de la traducción visto por el lane;
   - `g`: `Go.t0`; `s0`/`s1`: `Sent.t0`/`t1`; `on0`/`on1`: los sellos;
   - `parts`/`lists`: del `Go` y del `Sent`.
3. **Ocupación de la placa en [t0, t1]:** `busy` = fracción cubierta por la
   unión de `[on0, on1]` de todos los envíos.
4. **Estado del hilo del título que mandó W en [t0, q]:** esperas
   registradas, quién las terminó (hilo del relay o `"the card"` en la
   cadena, otro hilo, nadie) y las muestras (`Sample`) en código propio
   contra dentro de llamadas nuestras.
5. **Cómo terminó el episodio:** `Stand.c` y `Stand.d >> 8 & 0xff` dicen qué
   salió y de qué tipo. Si salió algo distinto de V (otra cola), el episodio
   lo terminó esa otra entrada, no V.

**Control de validez (obligatorio).** La suma de `Stand` con cabeza de valor
por frame tiene que dar ±20 % del `lane_stood value_ms` de los mismos
segundos (`VICTORY_QUEUE_STATS=1` en la misma corrida). Si no, la unión o el
instrumento están mal y no se interpreta nada.

### 5.2 Patrones

Se aplican en este orden. Cada episodio recibe una clase, y se suman ms por
frame y por clase en los frames lentos y en los fluidos.

**A. La espera es larga porque la GPU tiene mucho trabajo propio del título
delante.** Las tres condiciones:
- `busy ≥ 0,8` durante el episodio;
- W **no** estaba en el lane al empezar (`q > t0`), y el hilo del título
  pasó la mayor parte de [t0, q] en una espera cuya cadena termina en la
  placa: un evento suyo terminado por `SetEvent` del relay después de un
  `on1`, o un `Poll` de fence que cambia cuando el relay hace `Told "a fence
  set"`;
- `q − (on1 del envío que liberó al título) ≤ 1,5 ms`. El título reacciona
  enseguida; lo largo es la GPU.

Señal complementaria: `"waiting for landings: lists in the air"` y
`card running submissions` dominan la cadena de esos frames.
*Significado:* la placa marca el ritmo. Achicar nuestro trabajo no acorta
la espera; acortar el trabajo de GPU sí.

**B. La espera es larga porque mandamos tarde el envío que escribe el
valor.** Las dos condiciones:
- W estaba en el lane temprano: `q ≤ t0 + 0,25·dur`;
- `s1 − q ≥ 0,5·dur`, con la mayor parte de esa demora de nuestro lado.

Subclases, según dónde está la mayor parte de `s1 − q`:
- **B1, traducción:** en `u − q` (lista `Ask::Lists` sin terminar;
  `Stand.d >> 16` > 0).
- **B2, cabeza de línea:** en `g − u` con la cola de W parada detrás de otra
  espera propia. Hay un `Stand` o una espera no cumplida de la cola de W que
  termina justo antes de `g`.
- **B3, el lane ocupado con otras cosas:** en `g − u` cubierto en ≥50 % por
  spans `Go`, `"the line: …"` o `Job::Map` de otras entradas.
- **B4, preparación propia:** en `s0 − g` sin juntado (`parts == 1`).
- **B5, aterrizaje o despertar:** cuando el valor lo escribe la CPU o un
  aterrizaje, en `Stand.t1 − Told(at = a)` ≥1 ms, o en el `Told` respecto
  del `on1` del envío que lo escribe (relay tardío).

*Significado:* la espera se acorta sin tocar el título, en traducción, orden
del lane, preparación o despertar.

**C. La espera es larga porque juntamos demasiado trabajo en un envío.**
Cualquiera de estas:
- W salió en un `Go` con `parts ≥ 2` (o `lists` alto), `s0 − g ≥ 2 ms` y la
  placa ociosa ≥50 % de [g, s0]. Las partes extra demoraron la llegada de W
  a la placa;
- lo mismo del lado de la GPU: la parte que espera V salió detrás de W en la
  misma cola FIFO, y `on1(W) − on0(W)` incluye partes juntadas después de la
  escritura. Sin sellos por parte (§1.2-9) solo se ve como `parts ≥ 2` y
  `on1 − on0` grande; se marca "C probable".

Confirmación: el A/B con `VICTORY_JOINS=1` en la misma escena baja
`value_ms` o el frame ≥20 % sin subir el trabajo real de la placa
(`drm-engine-gfx`). Si el A/B no mueve nada, C se descarta aunque se vea el
patrón.

**D. La espera es larga porque la GPU está ociosa esperando otra cosa.**
`busy ≤ 0,3` durante el episodio, y además:
- **D1, CPU del título:** W no estaba en el lane (`q ≥ t1 − 0,5 ms`, o
  escritor CPU) y el hilo del título que lo manda pasó [t0, q] corriendo
  código propio (muestras fuera de nuestras llamadas) o en esperas que
  terminó **otro hilo del título**, IO o `XMemMapPhysicalPages`/DirectStorage
  (spans `"the title's …"`), no el relay;
- **D2, driver:** el bloque "sent, the card not started yet" (`s1 → on0`)
  ≥1 ms con la placa ociosa antes. Es tiempo de vkd3d, RADV o kernel; si se
  activa `VKD3D_QUEUE_PROFILE`, desglosarlo con `overhead`;
- **D3, nuestro hilo trabaja en otra cosa:** mientras el lane está parado, el
  título está esperándonos en `"a submission waits for room in the line"`,
  `title_drain` u otro span nuestro. La placa espera al título, que espera
  algo nuestro.

### 5.3 Regla de decisión

- **Causa principal:** la clase que suma ≥50 % de los ms de `Stand` de valor
  por frame **en los frames lentos**, y cuya diferencia lento − fluido
  explica ≥50 % de la diferencia de `value_ms` lento − fluido (12–19 contra
  2–4 ms).
- Si ninguna clase llega, se informan las dos mayores y "sin causa única".
  No se fuerza una conclusión.
- **Turnarse.** "El lane y la GPU se turnan" se confirma si, en los frames
  lentos, la placa ociosa entre envíos (`"the card … idle between them"`,
  `report.rs:673-685`) es ≥30 % del frame **y** la cadena de ese tiempo
  ocioso pasa por el lane (`"the line: …"`, `"submit: …"` o `Stand`). Si la
  cadena pasa por hilos del título, la placa no espera al lane sino al
  título (D1).
- Si W casi siempre falta del lane al empezar (`q > t0`) y el hilo del
  título está en A o D1, la frase "el título espera valores que escribe la
  placa" de `docs/drops-2026-12-04.md:19-22` queda corregida a "el lane
  espera al título". Eso es lo que sugiere §0.3, pero no está medido.

### 5.4 Qué no se puede distinguir con este plan

- Las escrituras de valor que hace la CPU del título (no hay hook). Solo se
  ven por el primer momento en que el lane las encuentra cumplidas, con
  resolución de 1 ms (`behind.rs:309`).
- La parte de `on1 − on0` que pertenece a cada parte juntada (§1.2-9).
- El efecto del sampler sobre la CPU del título. Mitigación: repetir algunas
  capturas lentas con `VICTORY_TIMELINE_SAMPLE=0` (§4.6) y comparar la
  proporción de clases. Si cambia más de 10 puntos, D1 no es confiable.

---

## 6. Orden de trabajo sugerido

1. Implementar §4.1–4.5 (y §4.3-6 `VICTORY_JOINS`). Correr el test de §4.7.
2. Compilar con `PROFILE=diag ./build.sh`. Verificar que
   `crates/victory-shader/src` no cambió respecto del release que llenó la
   caché.
3. **Calibración:** diag con `VICTORY_QUEUE_STATS=1`, sin timeline, misma
   escena. Comparar con release (§2.4). Anotar los segundos de entrada al
   mundo y del arresto respecto de la línea `"the timeline's wrappers are
   in"`. Esa línea solo sale con `VICTORY_TIMELINE`; si no está, usar el
   primer `"command queue created"` como aproximación (es la misma fase de
   carga) y declararlo.
4. **Captura:** la cadena de §3.2, con `VICTORY_QUEUE_STATS=1` en la misma
   corrida para el control de validez de §5.1.
5. **A/B C:** dos corridas con la misma escena, `VICTORY_JOINS=1` contra el
   valor por defecto, sin timeline y con `VICTORY_QUEUE_STATS=1`.
6. **Análisis:** unir los `*.lane.tsv` según §5.1, clasificar según §5.2 y
   decidir según §5.3.
