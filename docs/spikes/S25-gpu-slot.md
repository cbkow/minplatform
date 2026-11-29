# S25 - a frame that stays on the card between two processes (2026-11-28)

**Why.** A frame provider that decodes on a GPU with memory of its own (canon rows 623, 630) brings every frame to
host memory for the link's shared block, and the host uploads it again to draw it: two trips across the bus. Measured
on the Windows machine with a real provider, the decode itself made 266 frames a second at every size, and the trip
back to memory cut that to 63 at 6144 x 3456 (170 MB a frame in half floats) - below what the same provider makes
on the CPU at smaller sizes. On macOS the question does not arise: the GPU's memory is the host's, and a shared slot
is wrapped as a texture as it is.

**The question.** On Windows, can one process write a frame through CUDA into a Direct3D 12 buffer that ANOTHER
process made, named and reads on the card - with no trip through host memory, and the writer needing no Direct3D of
its own?

**Pass bar.** 240 frames of 6144 x 3456 half-float RGBA (170 MB each), each one written by the writer process and
then copied on the card by the host process into a buffer of its own: **200 frames a second or more**, and the
host's Direct3D reads in the slot what the writer's CUDA wrote (the first and last 4 KB of frames looked at).

**Time box.** One evening.

**What is tried** (`spikes/s25-gpu-slot`, no decoder, no vendor's code: a pattern). The host: a Direct3D 12 device on
the NVIDIA card, a buffer made with the shared heap flag, a shared handle for it under a name. The writer, started
by the host and told the name: CUDA's driver interface found at run time in the installed driver, the named buffer
imported as external memory (`cuImportExternalMemory`, a Direct3D 12 resource, by name), mapped to a device pointer,
and each frame - filled on the card, as a decoder would leave it there - copied into it card to card, the card
waited for, then "ok" on a pipe. The host then copies the slot on the card into its own buffer (what a viewer does
into its texture) and waits for that. For comparison the writer also brings the same frame to host memory.

**What is NOT tried.** A real decoder's context and stream; a texture in place of a buffer; a fence shared by both
sides in place of each side waiting for its own work; a card other than the host's; what happens when either
process dies; any system but Windows; any card but NVIDIA's.

## Verdict

(not run yet)
