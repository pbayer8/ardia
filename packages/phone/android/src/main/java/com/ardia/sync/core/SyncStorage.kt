package com.ardia.sync.core

import java.io.IOException

open class SyncStorageUnavailable(message: String) : IOException(message)

class SyncReadDeferred : IOException()

interface SyncStorage {
    val name: String

    fun names(path: List<String>): List<String>?

    fun isDirectory(path: List<String>): Boolean

    fun makeDirectory(path: List<String>)

    fun removeTree(path: List<String>)

    fun readOrder(path: List<String>, names: List<String>): List<String> = names.sorted()

    fun finishRead(path: List<String>) = Unit

    fun read(path: List<String>): ByteArray

    fun <T> readOpened(path: List<String>, open: (ByteArray) -> T): T = open(read(path))

    fun write(path: List<String>, bytes: ByteArray)

    fun remove(path: List<String>): Boolean

    fun ageMillis(path: List<String>): Long?
}
