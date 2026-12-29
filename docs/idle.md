# Idle policy

The compositor exposes ext-idle-notify (v1 and its v2 input-only request) and
zwp-idle-inhibit v1 on its own single-output logical seat. It does not read
desktop activity outside that seat or change any host setting.

Each notification starts active and uses a monotonic timeout from its
creation or most recent legitimate input. Keyboard transitions, pointer
button events, nonzero movement and scroll from the backend count; client
surface commits, focus changes, synthetic VT releases and control requests
do not. A timeout of zero fires on the next eligible compositor tick. No
repeat idled/resumed events are sent. The input-only v2 request always
ignores inhibitors.

An ordinary notification does not enter idle while a visible mapped surface
owns an inhibitor. Inhibitors follow logical scene visibility: workspace,
minimize, mapped surface tree, fullscreen policy, layer geometry and opaque
occlusion. Multiple inhibitors are independent objects. Unmapping, destruction,
client disconnect or native VT loss removes their effect; a new timeout
starts when the last relevant inhibitor disappears. Acquiring a late
inhibitor on an already-idled seat is not new input and does not emit false
resumed events. The nested backend observes its own logical scene, not whether
an external host compositor obscures its host window.

Registration is bounded (32 notification and inhibitor objects of each kind
per client, 256 each globally); excess registrations receive a fatal protocol
error and are cleaned up with the connection. Occlusion arithmetic limits
the traversal and fragmented region count. No screenshot or GPU sampling
is used to detect visibility.

No idle event currently performs display power management, screen blanking,
locking, suspension or any host OS action. Actual native DPMS/suspend and
production authentication are separate, unimplemented milestones. The
existing lock protocol is test-only.

```sh
./scripts/check
./scripts/check --drm
```

Private real clients and controlled time test timeout transitions, input-only
behavior, duplicate inhibitors, visible/unmapped/minimized/fully occluded
surfaces, inactive output and resource cleanup. No actual input device is opened.
