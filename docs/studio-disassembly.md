# Inspect the native code Studio built

In **Code editor**, build the current source, then select **Inspect assembly**.
The listing shows the local package's application ID, version, architecture,
code length, entry offset and instruction offsets. File and line annotations
appear where present in the linked ELF. This is a read-only view of machine
instructions, not original or reconstructed source, and it does not read,
run or change the device. Changing the editor input or target requires a
matching build before another listing is shown.

Studio preserves the linked ELF alongside each generated package, including
AVR builds that do not provide fault source symbols. Before inspection it
checks that the ELF is unchanged from the successful build, and that its
machine type, executable section, bytes and entry match the application
package. The disassembler receives a private copy of that exact snapshot.
Source-line lookups use debug information only; Studio does not include
source file contents in the listing.

For RISC-V and ARM the tool is **LLVM objdump** in **Settings**. AVR and
Xtensa use the objdump beside the configured target GCC executable.
[Narrow disassembly options from LLVM](https://llvm.org/docs/CommandGuide/llvm-objdump.html)
and [GNU binutils](https://sourceware.org/binutils/docs/binutils/objdump.html)
restrict it to the linked app's executable section. A missing or
incompatible tool stops inspection rather than fabricating a listing.
Inspection limits are 16 MiB for the ELF, 128 KiB for output and eight
seconds for the disassembler, on a desktop worker.

The test builds and disassembles real RV32, Cortex-M Thumb, AVR and Xtensa
applications; tests ID/version filtering, changed symbol file rejection,
mismatched application code, source annotations and headless GUI rendering.
It is an offline static inspection tool, not live source-level stepping
or a verification of which bytes are installed on hardware.
