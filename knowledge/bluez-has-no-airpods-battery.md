---
type: reference
title: BlueZ reports no battery at all for AirPods
description: The device object carries no org.bluez.Battery1 interface, which is why a userspace daemon is a hard requirement rather than a convenience
tags: [bluez, airpods, battery]
status: stable
verified:
  - by: busctl introspect against a connected AirPods Pro 3 on Arch, BlueZ 5.x
    at: 2026-08-16
---

# What the bus actually offers

With AirPods Pro 3 paired, bonded, trusted and connected, the BlueZ device
object exposes exactly four interfaces:

```
org.bluez.Bearer.BREDR1
org.bluez.Bearer.LE1
org.bluez.Device1
org.bluez.MediaControl1
```

Asking for the battery fails outright:

```
$ busctl --system get-property org.bluez /org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF \
    org.bluez.Battery1 Percentage
Failed to get property Percentage on interface org.bluez.Battery1: No such interface 'org.bluez.Battery1'
```

BlueZ does publish `Battery1` for headsets that report battery through the
Handsfree Profile's `AT+IPHONEACCEV` or through the Battery Service over GATT.
AirPods do neither in a way BlueZ picks up, so stock BlueZ never learns the
numbers.

# Why it matters here

This is why Pods needs a daemon of its own. Stock BlueZ carries no per-pod or
case battery for AirPods on D-Bus, and no stock Omarchy command or PipeWire
property carries it either.

The Pods daemon has two battery inputs: the battery packet on the AAP control
link, and Apple's BLE proximity adverts, which it reads with the pods' two
proximity keys. It publishes the readings in its status document and in the
`Batteries` property of its own D-Bus interface, `com.superwhisper.Pods1`.

Per-pod battery is also not something a single BlueZ percentage could express:
left, right and case each report their own level and charging flag.
