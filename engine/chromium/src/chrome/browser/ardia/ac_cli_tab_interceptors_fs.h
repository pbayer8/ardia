// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_TAB_INTERCEPTORS_FS_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_TAB_INTERCEPTORS_FS_H_

#include <cstddef>
#include <filesystem>
#include <string>
#include <string_view>
#include <system_error>

#if !defined(_WIN32)
#include <cerrno>
#include <cstring>
#include <fcntl.h>
#include <limits.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

namespace ardia {

inline constexpr size_t kMaxInterceptorPathBytes = 4096;

inline bool FailFs(std::string* error, std::string_view msg) {
  if (error) *error = std::string(msg);
  return false;
}

inline bool ValidateInterceptorPathSyntax(std::string_view path,
                                          std::string* error) {
  if (path.empty() || path.size() > kMaxInterceptorPathBytes) {
    return FailFs(error, "path must be a non-empty absolute path");
  }
  for (char ch : path) {
    if (ch == '\0' || ch == '\r' || ch == '\n') {
      return FailFs(error, "path contains control characters");
    }
  }
  const bool posix_abs = path[0] == '/';
  const bool win_abs =
      path.size() >= 3 &&
      ((path[0] >= 'A' && path[0] <= 'Z') ||
       (path[0] >= 'a' && path[0] <= 'z')) &&
      path[1] == ':' && (path[2] == '\\' || path[2] == '/');
  if (!posix_abs && !win_abs) return FailFs(error, "path must be absolute");
  size_t pos = 0;
  while (pos < path.size()) {
    size_t next = path.find_first_of("/\\", pos);
    std::string_view seg = next == std::string_view::npos
                               ? path.substr(pos)
                               : path.substr(pos, next - pos);
    if (seg == "..") {
      return FailFs(error, "path must not contain parent traversal (..)");
    }
    if (next == std::string_view::npos) break;
    pos = next + 1;
  }
  return true;
}

inline bool IsAllowedPlatformRootSymlink(const std::filesystem::path& prefix) {
#if defined(__APPLE__)
  const std::string p = prefix.string();
  if (p == "/tmp" || p == "/var") {
    std::error_code ec;
    const auto target = std::filesystem::read_symlink(prefix, ec);
    return !ec && (target == "private/tmp" || target == "private/var");
  }
#else
  (void)prefix;
#endif
  return false;
}

inline bool HasDisallowedSymlinkInPath(const std::filesystem::path& fs_path,
                                       std::string* error) {
  std::filesystem::path prefix;
  std::error_code ec;
  for (const auto& part : fs_path) {
    prefix /= part;
    if (prefix == fs_path.root_path() || part == "/" || part == "\\") continue;
    const auto st = std::filesystem::symlink_status(prefix, ec);
    if (ec) return !FailFs(error, "path component could not be inspected");
    if (std::filesystem::is_symlink(st)) {
      if (prefix != fs_path && IsAllowedPlatformRootSymlink(prefix)) continue;
      return !FailFs(error, "symlinks are not allowed in path");
    }
  }
  return false;
}

inline bool ResolveValidatedInterceptorRegularFile(const std::string& path,
                                                   std::string* canonical_out,
                                                   std::string* error) {
  if (!ValidateInterceptorPathSyntax(path, error)) return false;
  const std::filesystem::path fs_path(path);
  if (HasDisallowedSymlinkInPath(fs_path, error)) return false;
#if !defined(_WIN32)
  int fd = ::open(path.c_str(), O_RDONLY | O_NONBLOCK | O_NOFOLLOW | O_CLOEXEC);
  if (fd < 0) {
    if (errno == ELOOP) return FailFs(error, "symlinks are not allowed");
    if (errno == ENOENT) return FailFs(error, "file does not exist");
    return FailFs(error, std::strerror(errno));
  }
  struct stat st;
  const bool ok = ::fstat(fd, &st) == 0 && S_ISREG(st.st_mode);
  if (ok && canonical_out) {
#if defined(__APPLE__)
    char buf[PATH_MAX];
    *canonical_out = ::fcntl(fd, F_GETPATH, buf) == 0 ? std::string(buf) : path;
#elif defined(__linux__)
    char buf[PATH_MAX];
    const std::string proc = "/proc/self/fd/" + std::to_string(fd);
    const ssize_t n = ::readlink(proc.c_str(), buf, sizeof(buf) - 1);
    *canonical_out = n > 0 ? std::string(buf, static_cast<size_t>(n)) : path;
#else
    *canonical_out = path;
#endif
  }
  ::close(fd);
  return ok ? true : FailFs(error, "path must be a regular file");
#else
  std::error_code ec;
  const auto st = std::filesystem::symlink_status(fs_path, ec);
  if (ec) return FailFs(error, "file does not exist");
  if (std::filesystem::is_symlink(st)) {
    return FailFs(error, "symlinks are not allowed");
  }
  if (!std::filesystem::is_regular_file(st)) {
    return FailFs(error, "path must be a regular file");
  }
  if (canonical_out) {
    const auto canon = std::filesystem::canonical(fs_path, ec);
    *canonical_out = ec ? path : canon.string();
  }
  return true;
#endif
}

inline bool ValidateInterceptorRegularFile(const std::string& path,
                                           std::string* error) {
  return ResolveValidatedInterceptorRegularFile(path, nullptr, error);
}

inline bool ValidateInterceptorDirectory(const std::string& path,
                                         std::string* error) {
  if (!ValidateInterceptorPathSyntax(path, error)) return false;
  const std::filesystem::path fs_path(path);
  if (HasDisallowedSymlinkInPath(fs_path, error)) return false;
  std::error_code ec;
  const auto st = std::filesystem::symlink_status(fs_path, ec);
  if (ec) return FailFs(error, "directory does not exist");
  if (std::filesystem::is_symlink(st)) {
    return FailFs(error, "symlinks are not allowed for download directory");
  }
  if (!std::filesystem::is_directory(st)) {
    return FailFs(error, "path must be a directory");
  }
  return true;
}

}

#endif
