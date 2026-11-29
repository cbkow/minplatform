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

## Verdict: PASS (2026-11-28, the Windows machine: RTX 4090, the spike at head `0e203b7`, its first run)

Yes. The writer imports the host's buffer by its NAME alone, with no Direct3D of its own, and what its CUDA writes is
what the host's Direct3D reads: the first and last 4 KB of 8 frames one after the other, then of every 16th frame,
held the frame's value each time.

| One frame | on the card, writer to slot to the host's buffer | the writer's copy alone | the host's copy alone | to host memory in the writer |
|---|---|---|---|---|
| 3072 x 1728 (41 MB) | 2547 a second | 8547 | 7607 | 265 |
| **6144 x 3456 (162 MB)** | **842 a second** (bar: 200) | 1745 | 2245 | 69 |
| 12288 x 6480 (608 MB) | 265 a second | 475 | 669 | 21 |

- A copy on the card moves about 280 GB a second; the trip to host memory about 11 to 13 GB a second (and a host
  would then pay an upload of the same size to draw the frame, which the last column does not count).
- The whole round at 6144 x 3456 takes 1.2 ms, the pipe between the two processes included: a provider whose
  decoder makes 266 frames a second would keep them all.
- At 12288 x 6480 the card path makes 265 frames a second where memory makes 21.

**What it means.** A frame can stay on the card from a provider's decoder to a host's draw, across two processes, on
Windows with an NVIDIA card - and the host stays the owner of the block, as the link has it for memory: it makes the
buffer, names it, and nothing is left when both ends are gone. The writer needs the installed driver's CUDA library
and nothing else.

**Still not known** (the list above stands): whether a real decoder lets its context be used for the import or wants
one given to it; a texture as the slot; a fence both sides share; two cards in one machine, where the host draws on
the other one; a process that dies with frames under way; how much card memory a window of slots may take.

**Next, if this is taken up:** a third kind of block in the link beside frames and sound - frames on a GPU - with
what a host and a provider must each say to agree on one (the system's GPU interface, the adapter, the resource's
kind), and a fall back to memory wherever they do not. That is a design with rulings of its own, not part of this
spike. The spike dies here; nothing of it becomes a crate.

**Added the same night: the two-card case.** With `S25_HOST_CARD=other` the host's Direct3D is on the machine's other
GPU (an integrated one, no screen on it) while the writer's CUDA stays on the NVIDIA card: the import is refused
(error 1) and nothing else happens. A host and a provider on different cards find out at the attach, cleanly.

**And a real decoder (a frame provider's, outside this repository):** its GPU pipeline's own context takes the
import; a 6144 x 3456 frame written into such a buffer is byte for byte the frame its memory path gives, at 272
frames a second where memory gives 64.
