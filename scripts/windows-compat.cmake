# ggml drops the "lib" in front of its library names on Windows, but Rust looks for "libggml.a".
include_guard(GLOBAL)
macro(add_library name)
  _add_library(${ARGV})
  if(NOT "${ARGN}" MATCHES "ALIAS|IMPORTED|INTERFACE")
    set_target_properties(${name} PROPERTIES PREFIX lib)
  endif()
endmacro()
