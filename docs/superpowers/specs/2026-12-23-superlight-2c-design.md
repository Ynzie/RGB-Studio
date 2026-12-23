# The Logitech PRO X SUPERLIGHT 2c on the Peripherals page

## Why
The user's new mouse stores its settings in a newer way (profile format 7). The driver knows formats 1 to 5, and refuses it.

## What there will be
Saved on the mouse itself, from the Peripherals page:
- Five DPI speeds, 100 to 44,000. One value for both directions, or left-right and up-down apart.
- The polling rate for wireless (up to 8000 Hz) and for the cable (up to 1000 Hz), each on its own.
- The lift-off distance of each speed.
- All five buttons with the actions the page has already, and macros.
- The battery's level.
- One card for one mouse, by cable or by receiver.

As for other mice: a backup before the first change, and every save is read back and compared. Older mice work as before.

## What there won't be
G HUB's bunny hopping and click settings (it isn't known where they are). Setting this mouse's DPI live. Format 6 or anything else unknown.

## Format 7
Read from a real one. 255 bytes:

| at | what |
|---|---|
| 0, 1 | wireless and cable rate: 0 to 6 = 125, 250, 500, 1000, 2000, 4000, 8000 Hz |
| 2, 3 | the speed it starts with; the speed while a DPI shift button is held (the latter is inferred) |
| 4 + 5k | five speeds: X, Y (u16, little-endian), lift-off distance |
| 29 to 47 | color, power, sleep times: not ours, never changed |
| 48 + 4k | 16 button bindings, coded as in the older formats |
| 112 to 207 | a second row of bindings and a name. It is empty on the mouse that was read, so where one ends isn't sure |
| 208 to 252 | lights: never changed |
| 253 | CRC-16/CCITT-FALSE, big-endian |

An unused speed is written as 0, as in the older formats (inferred: all five were in use).

## Decisions
- **By cable the mouse answers on every device index.** Index 255 is asked first: a mouse that answers there is plugged in directly, and the others aren't asked.
- **The id.** A mouse with format 7 is known by a hash of its unit id (feature 0x0003), so the page's id and the backup's name (`logi-u<hash>-sector1.bin`) are the same by cable and by receiver. Older mice keep the id and the backup's name they have, or their saved live DPI and backups would be lost. A format 7 mouse never uses a backup with an older name: another mouse on the same kind of receiver may have made it.
- **Lift-off names.** Solaar has both 0 to 2 and 1 to 3 for low, medium, high. Until that is settled the driver has no names, the page shows no choice, and the stored values stay.
- **Rounding.** The mouse lists its DPI as ranges with their own steps. The page and the driver round to them. A value that is on the mouse already is left alone.
- **A mouse that falls asleep during a save.** It is waited for, and the sector is written once more. If that fails too, the driver keeps what was there, so that Save works again; after a restart "Restore original" is offered.
- **No answer isn't "blank".** While saving, a macro sector that couldn't be read stops the save. It used to count as free. (Older mice may answer with an error where there is nothing; for them only silence stops it.)
- **Late answers.** Each request has its own number, so that a late answer to an earlier one isn't taken for the next.
- **Another profile after a broken save.** If the mouse went on to another one, Save and Restore still go to the one that broke, and select it again.
- **Macros.** All of 112 to 207 is searched for links to macro sectors, so that none is overwritten. A macro goes into a sector nothing uses, so the old profile stays whole until the new one is written. Buttons are only sent when one changed.
- **Restoring macros.** They come before the profile. If another profile has its own macro in that sector by now, the original goes to a blank sector and is linked there.
- **The battery** is asked once a minute while the page is shown, with a command that only reads.
