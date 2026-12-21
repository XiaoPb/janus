# GH3220 offline production tests

## Open and use

1. Open **GH3220 Offline Production Test** from the Toolbox.
2. Try **Built-in Synthetic Fixture**, or import the separate **Plan** and **Fixture** JSON files. A capture CSV or receive log cannot replace either file.
3. Check the displayed filenames and choose **Run**. The order is prepare, chip init, chip ID, base noise, PPG Noise, LPCTR, environment change, LPLCTR, then finish. Only selected measurements run. An LPLCTR run waits for explicit environment confirmation; you can cancel instead.
4. Review step results, raw channel readings, and the final status-bar verdict. The finish row means offline state cleanup, not a device operation. Changing tabs does not stop the run; closing the tool tab cancels and clears it.

## File formats and decisions

Each file is limited to 128 KiB. Both must use `version: 1`; `model`, `protocol`, and `firmware` must match exactly between `expected` and `observed`. Only `gh3220` / `gh-uprotocol` are supported. Fixtures must declare `"synthetic": true`; this is not authentication of their origin.

- A plan's `measurements` selects from `chip_init`, `chip_uid`, `base_noise`, `ppg_noise`, `lpctr`, and `lplctr`. Each item has a `timeout_ms` and up to 64 per-channel thresholds. `fail_action` accepts `stop` or `continue`. The environment gate has a separate `environment_timeout_ms`.
- Each `thresholds` entry represents one channel. Operators are `lt`, `le`, `gt`, `ge`, `eq`, `ne`, inclusive `range`, and `present`. Threshold values must be finite (`present` takes no value), and a range's lower bound cannot exceed its upper bound.
- The fixture's `readings` connect an item to `delay_ms` and an `observation`. Use `kind: values` for raw unsigned 16-bit integers, or `kind: disconnected` to rehearse a disconnect. Missing values, channel count mismatches, timeout, and simulated disconnects report an error rather than passing. Thresholds are supplied by the plan and are not calibrated device specifications.

![GH3220 offline production-test rehearsal screen](../images/factory.jpg)

*The built-in synthetic fixture completes the offline rehearsal and displays PASS; this is not a hardware acceptance result.*

## Minimal example

Plan:

```json
{
  "version": 1,
  "expected": {"model": "gh3220", "protocol": "gh-uprotocol", "firmware": "synthetic-1"},
  "fail_action": "stop",
  "environment_timeout_ms": 120000,
  "measurements": [
    {"item": "chip_init", "thresholds": [{"operator": "eq", "value": 1}], "timeout_ms": 1000}
  ]
}
```

Fixture:

```json
{
  "version": 1,
  "synthetic": true,
  "observed": {"model": "gh3220", "protocol": "gh-uprotocol", "firmware": "synthetic-1"},
  "readings": [
    {"item": "chip_init", "delay_ms": 120, "observation": {"kind": "values", "values": [1]}}
  ]
}
```

Chip initialization should pass with this pair. Changing the fixture value to `0` should fail that item. Adding LPLCTR makes the run wait for environment confirmation before reading that item.

## Things to know

If **Run** is disabled, check that both inputs are present, IDs match, and the fixture declares synthetic data. A failed import leaves the prior selection visible but blocks a run; replace the invalid input with a valid file of the same kind or choose the built-in fixture. Results stay in memory and are not automatically saved or exported. The tool does not connect to devices, access registers, or flash firmware. It is not a hardware acceptance record.
