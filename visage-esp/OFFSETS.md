# GTA V offsets и восстановленные правила

Проект и клиент называются **godplays**. Источник offsets: статический разбор `resource_100` из `Godplayer.exe`, с последующей отдельной реализацией. Оригинал и `Dmahub-recovered` не модифицированы. Адреса команд указаны относительно исходного image base `0x140000000`; смещения ниже — относительно runtime module base.

## Принятая идентичность PE

```text
TimeDateStamp = 0x66F2B4C5
SizeOfImage   = 0x4840400
architecture  = x64
```

Имена `GTA5.exe` и `GTA5_Enhanced.exe` распознаются при поиске, но без точного совпадения обоих полей клиент отклоняет build. Это предотвращает применение старых offsets к обновлённой игре, но не доказывает поддержку обеих редакций.

`GameReader` получает `RuntimeProfile` с абсолютными адресами local slot, camera и list root. Подтверждённый профиль использует fixed offsets ниже. `src/signatures.rs` также содержит wildcard pattern parser, unique-match scanner и signed RIP-relative resolver. Recovered-сигнатуры не активированы: в проверенном локальном `C:\Games\GTAV\GTA5.exe` нужные patterns не найдены, а replay/entity layouts несовместимы. Сканер не используется для небезопасного fallback на предполагаемые адреса.

## Global pointers / replay pool

```text
local_slot = *(u64 *)(base + 0x25C4510)
local      = *(u64 *)(local_slot + 8)

camera_ptr = *(u64 *)(base + 0x2030BB0)
view_proj  = camera_ptr + 0x250                 // 16 float32

list_root = *(u64 *)(base + 0x1F883C8)
replay    = *(u64 *)(list_root + 0x18)
header    = replay + 0x100
entries   = *(u64 *)(header + 0x00)
capacity  = *(u32 *)(header + 0x08)             // accepted: 1..4096
current   = *(u32 *)(header + 0x10)             // accepted: <= capacity

entry[i]  = entries + i * 0x10
entity    = *(u64 *)(entry[i] + 0)
id        = *(u32 *)(entry[i] + 8)
```

Каждый указатель проверяется на диапазон пользовательского адреса. Пул читается постранично; ID нельзя трактовать как pointer. Нативная реализация обходит `capacity` и отбрасывает пустые/невалидные записи, а `current` использует только для проверки структуры. Это подтверждено самим оригиналом: `0x140156FBE` загружает capacity из `header+8`, `0x140156FC4` загружает current из `header+0x10`, `0x140157000..0x14015700B` задаёт размер `capacity << 4`, а цикл `0x140157320..0x140157331` сравнивает индекс с сохранённым capacity. Уменьшать обход до `current` нельзя: активный счётчик не является верхней границей этого цикла.

## Entity record

```text
0x060..0x08C  three row vectors, stride 0x10
0x090          position: float32[3]
0x0AC          общий visibility byte (nonzero = visible), НЕ raycast
0x280          health: float32; accepted 0..100000
0x410..0x49C  nine local bone float32[3], stride 0x10
0x10A8         follow pointer: null OR confirmed owner relation selects Player
0x10B8         player-info pointer candidate
0x150C         special field observed in original, not used by native client
```

При наличии свежей локальной позиции сначала читаются только `12` байт `entity + 0x90`. Это **только ранний distance gate**: failed/non-finite position отбрасывает запись, дистанция больше `max_distance` пропускает полную обработку. При отсутствии `local_position` prefilter не выполняется: ESP не скрывает сущности из-за отсутствия локального origin, но Aim и радар остаются запрещены.

Для каждой принятой сущности заново читаются `0x4B0` байт, отдельно `follow` и опционально name chain. Полная запись, а не prefilter, остаётся источником position, transform, девяти костей, health и visibility: эти динамические данные не кэшируются и каждый кадр остаются свежими для ESP/Aim. Оригинал проверяет health до `100000.0` (`0x140158258..0x140158268`). Нативная полоса использует `/200` для Player и `/100` для NPC: это UI-нормализация, а не универсально подтверждённый max-health. Полоса может располагаться снизу (default) или слева от bone-derived bounds.

Player/NPC relation:

```text
player candidate =
    follow == null
    OR (valid follow AND *(u64 *)(follow + 0x240) == entity)
```

Это **альтернатива**, не два одновременных требования. Невалидный follow отбрасывается; ошибка чтения не приравнивается к null. При несовпавшем owner сущность считается NPC и рисуется только при включённом NPC filter. Связь `follow+0x240` восстановлена из `0x140D0C97..0x140D0D4F`; текущий live-кадр дал 34 Player с confirmed relation и девятью принятыми костями у каждой. Это ещё не полноценная проверка на разнообразных живых NPC.

Name chain:

```text
player_info = *(u64 *)(entity + 0x10B8)
names       = *(u64 *)(player_info + 0x20)
name_ptr    = *(u64 *)(names + 0x5F0)
text        = printable ASCII, NUL-terminated, at most 64 bytes
```

Опорные команды: health `0x1401581B4`; follow `0x140158CA0..0x140158CFD`; name `0x140158D12..0x140158D8E`. Семантика follow/name ещё требует live-сопоставления.

Name chain выполняется только для принятого Player с включёнными именами, после успешного parse и окончательного distance filter. Имена кэшируются по `(entity pointer, replay ID)` с TTL `name_refresh_secs` (default `5 s`); отсутствие имени тоже кэшируется. Повторное использование pointer с новым ID не наследует старое имя. Это не замедляет обновление position/bones/health и не создаёт stale Aim-координаты.

## Bone transform

Для local `(x, y, z)`, row vectors `m60`, `m70`, `m80`:

```text
world.x = m60.x*x + m70.x*y + m80.x*z + position.x
world.y = m60.y*x + m70.y*y + m80.y*z + position.y
world.z = m60.z*x + m70.z*y + m80.z*z + position.z
```

Это не generic matrix4 multiply. См. `0x1401583C5..0x14015851E`. Bone-validity byte выводится из координат, а не читается из сущности.

Нативный фильтр:

- finite local и world;
- absolute local components `< 5.0`;
- squared local length >= приблизительно `1.0e-7`;
- world distance от entity position `< 5.0`.

Пороги восстановлены по `0x1401582E7..0x14015851E` и константам `.rdata`: `0x26A444 = 5.0`, `0x26B54C ≈ 1.0e-7`. Дополнительного ограничения local squared length `< 25` в оригинале нет; оно удалено из нативного фильтра.

## Skeleton edges и границы ESP

Анатомические названия девяти записей в данных не восстановлены. В меню используется **предварительная** таблица только для отображения:

```text
0 Голова    1 Кисть Л   2 Стопа Л
3 Локоть Л  4 Кисть П   5 Стопа П
6 Таз       7 Шея       8 Грудь
```

Это не утверждение о настоящих bone tag: предположение основано на назначении маркера головы для `0` и форме edge graph. Перед использованием как анатомической привязки нужна проверка целей в игре. Изменение подписи не меняет `aim_bone`, `aim_bones_mask`, кандидатов или сохранённый JSON.

Таблица renderer оригинала находится по RVA `0x26A6D0` (file offset `0x268CD0`). Нативный клиент использует следующие пять пар индексов:

```text
(0, 7), (7, 8), (8, 3), (3, 1), (8, 4)
```

Пара `(4, 4)` служит sentinel; последующие байты не продолжают edge list. Это восстановленные статические связи, а не подтверждённая визуально анатомическая топология.

`position` — origin около таза, **не стопы**. Для верха/низа бокса используются min/max спроецированных валидных костей, а не `position.z + constant`. Ширина — max ширины костей и `0.42 * height`, ограниченная 8 px и одной третью viewport; центр X — среднее спроецированных костей, ограниченное диапазоном костей. Имя располагается над этими bounds, HP снизу/слева по настройке, distance ниже HP при bottom layout.

## Projection

Пусть `M` — 16 float32 по `camera+0x250`, мир `(x,y,z)`:

```text
clip_x = M[0]*x + M[4]*y + M[8]*z  + M[12]
clip_y = M[1]*x + M[5]*y + M[9]*z  + M[13]
clip_w = M[3]*x + M[7]*y + M[11]*z + M[15]

ndc_x = clip_x / clip_w
ndc_y = clip_y / clip_w
screen_x = (ndc_x + 1) * viewport_width  * 0.5
screen_y = (1 - ndc_y) * viewport_height * 0.5
```

Принимаются finite values, `clip_w > 0.05`, `abs(ndc) <= 4`. Helper оригинала: `0x140153CC0..0x140153E02`. Он использует origin и dimensions окна; нативный клиент учитывает клиентскую область через `ClientToScreen`.

## Ограничения

Offsets не являются универсальными для любого обновления GTA. Bone-derived bounds устраняют прежнее использование pelvis origin как стоп, а relation и пять edges восстановлены из оригинала. Тем не менее разнообразная live-валидация NPC, skeleton topology и health scale не завершена; их нельзя считать подтверждёнными только на основании unit-тестов или одного live-кадра.

Общий visibility byte не доказан как проверка стен или per-bone collision. В recovered `bone_visibility` всегда `None`; готового read-only live collision provider нет. Поэтому godplays не выдаёт этот фильтр за настоящий live wall check и не останавливает Aim по неподтверждённой occlusion-маске.
