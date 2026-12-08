#pragma once
#include <string>

namespace net {
inline constexpr int OK = 0;
inline constexpr int ERR_IO_PENDING = -1;
inline constexpr int ERR_FAILED = -2;
inline constexpr int ERR_ABORTED = -3;
inline constexpr int ERR_TIMED_OUT = -7;
inline constexpr int ERR_CONNECTION_REFUSED = -102;
inline constexpr int ERR_NAME_NOT_RESOLVED = -105;

inline std::string ErrorToShortString(int error) {
  switch (error) {
    case OK: return "OK";
    case ERR_FAILED: return "FAILED";
    case ERR_ABORTED: return "ABORTED";
    case ERR_TIMED_OUT: return "TIMED_OUT";
    case ERR_CONNECTION_REFUSED: return "CONNECTION_REFUSED";
    case ERR_NAME_NOT_RESOLVED: return "NAME_NOT_RESOLVED";
    default: return "NET_ERR_" + std::to_string(error);
  }
}
}
