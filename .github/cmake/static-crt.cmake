# Used as CMAKE_TOOLCHAIN_FILE (environment variable) on the Windows CI runner.
#
# llama.cpp (built by llama-cpp-sys-2 through cmake-rs) declares CMake policies up to 3.28, so
# CMP0091 is NEW and the C runtime comes from CMAKE_MSVC_RUNTIME_LIBRARY, which defaults to the
# DLL runtime (/MD). cmake-rs passes /MT only as a compile flag, which that default overrides.
# Without this, llama.cpp needs MSVCP140.dll / VCRUNTIME140.dll at run time and the static-CRT
# Rust binaries fail to link (LNK2019 __imp_getenv ...). The rest of the .exe is /MT
# (.cargo/config.toml), so llama.cpp is too.
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded")
