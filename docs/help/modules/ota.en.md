# Firmware update (OTA)

## Open and use

Open the matching upgrade tool from Toolbox, then scan for and connect to the BLE target and read its current version. For SMP / MCUmgr, pick a ZIP and check the image. For Goodix, pick a BIN or a ZIP with one BIN and check Normal/Fast and partition mode. After reboot, reconnect and read the version.

## Things to know

The Goodix address is read-only in single-partition mode. Keep the power and connection stable and avoid concurrent commands. A completed upload is not proof of activation.

![SMP / MCUmgr update screen](../images/ota.jpg)

![Goodix update screen](../images/ota-goodix.jpg)
