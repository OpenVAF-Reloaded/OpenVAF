This document lists new supported constructs since transition to OSDI 0.4. 

Features up to and including OSDI 0.4
=====================================
- OSDI descriptor size for traversing the OSDI descriptor table in simulators not supporting OSDI 0.5 
- Support for reading param given flags of parameters in the instance and model data structures. This is pretty much self-explanatory. Look at the [OSDI 0.5 header file](openvaf/osdi/header/osdi_0_5.h). This one takes care of issue #76 in the original repository. 
- Support for writing nonzero resistive and reactive Jacobian contributions to an array of doubles. 
- List of model inputs (node pairs). 
- Functions for loading Jacobians with offset (for harmonic balance analysis). 
- --dump-unopt-mir, --dump-mir, --dump-unopt-ir, and --dump-ir options for dumpring the (unoptimized) MIR and LLVM IR. 
- Support for $fatal, $finish, and $stop. 
- Loops no longer crash the compiler. 
- Natures, disciplines, and the corresponding attributes exposed in OSDI API. 
- Natures of unknowns and residuals exposed in OSDI descriptor. TODO: switch branches and implicit equations. 
- $bound_step() fixed. 
- Initalization of instance parameters from model defaults now works. 
- Access to noise source type and parameters (white and flicker noise). 
- limexp() is now a stateless builtin (not an operator) so it can be used in conditionals that depend on OP. 

Verilog-A features supported by OpenVAF-Reloaded (OSDI 0.4->0.5)
================================================================

Verilog-A constructs that do not introduce hidden state
-------------------------------------------------------
- `absdelay()`
- indirect branch assignment, i.e. 
  `V(out) : 2*V(pin,nin) == 1;`
- bus-style net declarations (works only with constant indexing), e.g. 
  `input [0:3] d;`
- `laplace_nd`, `laplace_np`, `laplace_zd`, and `laplace_zp`
- module instantiation (via flattening)
- `$discontinuity`

Verilog-A constructs that introduce hidden state
-------------------------------------------------------
Hidden state is persistent for all NR iterations of the same timepoint. 
- `initial_step` and `final_step` global events
- `slew()`
- `last_crossing()`
- `transition()`
- `$random` and `$arandom` (`type` argument for `$arandom` not supported yet)
- `$dist_*` and `$rdist_*` family (`type` argument not supported yet)

OSDI API features
-----------------
- `absdelay()` API
- Access to stored Jacobian values
- Hidden state rotation (`accept()`)
- `transition()` API
- `$discontinuity` API
- simplification of the nature/discipline API
- Jacobian entry constness API

Compilation of Verilog-A modules
================================
Models are by default compiled without hidden state support. This is appropriate for compiling compact models that are not supposed to have hidden state, and even if they do, it does not affect the model's output (unintentionally introduced hidden state without consequences). 

To compile a device with hidden state support the command line option `-s` (`--hidden-state`) must be given. To inspect the list of hidden states of a model after the compilation is finished, pass the `--dump-hs` command line option. For Verilog-A constructs that introduce hidden state to work properly you must compile with `-s` and use a simulator that properly supports it (VACASK at this point). 

See the tests and demos in VACASK to find out more. 

Macros can be defined on the command line. `-D NAME=VALUE` defines the macro `NAME` with the text `VALUE`, just like `` `define NAME VALUE `` at the top of the root file. The text may contain operators and spaces, and a macro with arguments works too (`-D "SUM(x,y)=(x)+(y)"`). `-D NAME` defines the macro without a text, just like `` `define NAME ``: `` `ifdef NAME `` is true and `` `NAME `` expands to nothing. A `` `define `` of the same name in the source overrides the command line with the `macro_overwritten` warning. To make a value in the source a default that the command line can override, guard it with `` `ifndef NAME ``. 

Random generators
=================
The Verilog specification IEEE-1364 specifies the random generator and the corresponding code for generating the distributions provided by Verilog/Verilog-AMS. This generator uses a 32-bit state and is not very good (just like other 32-bit state random generators). Furthermore, the approach for generating other distributions from the basic uniform random generator is quite inefficient in IEEE-1364. OpenVAF tries to improve this to some extent by mixing the resulting values, avoiding the skipping of certain combinations, and introducing better algorithms for generating other distributions. The improved generators are used by default. If you want the old IEEE-1364 generators, pass the `--ieee1364` command line option. 
