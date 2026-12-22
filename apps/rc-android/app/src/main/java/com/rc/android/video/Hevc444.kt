package com.rc.android.video

import android.graphics.SurfaceTexture
import android.media.MediaCodec
import android.media.MediaFormat
import android.util.Base64
import android.view.Surface

internal const val HEVC_444 = 2

// HEVC Main / Main10 不代表支持 RExt。用默认解码器向临时 Surface 解一帧，不能仅凭 MIME 声明能力。
internal object Hevc444 {
    // x265：128×128 青色，8-bit yuv444p，Annex B VPS/SPS/PPS + IDR，无 SEI。
    private const val SAMPLE = "AAAAAUABDAH//wQIAAADAJ4IAAADAAAekoCQAAAAAUIBAQQIAAADAJ4IAAADAAAekAIEBAsslSSZXgLQEAAAAwAQAAADAZCAAAAAAUQBwXKGDEIkAAABKAGvHYD3z4DccGjoymB/M5WuvrNYbXjwY8A="

    val supported: Boolean by lazy { runCatching { probe() }.getOrDefault(false) }

    private fun probe(): Boolean {
        val mime = MediaFormat.MIMETYPE_VIDEO_HEVC
        val texture = SurfaceTexture(false)
        var surface: Surface? = null
        var codec: MediaCodec? = null
        try {
            surface = Surface(texture)
            codec = MediaCodec.createDecoderByType(mime)
            codec.configure(MediaFormat.createVideoFormat(mime, 128, 128), surface, null, 0)
            codec.start()
            val slot = codec.dequeueInputBuffer(100_000)
            if (slot < 0) return false
            val bytes = Base64.decode(SAMPLE, Base64.DEFAULT)
            codec.getInputBuffer(slot)?.put(bytes) ?: return false
            codec.queueInputBuffer(slot, 0, bytes.size, 1, MediaCodec.BUFFER_FLAG_KEY_FRAME or MediaCodec.BUFFER_FLAG_END_OF_STREAM)
            val info = MediaCodec.BufferInfo()
            for (attempt in 1..5) {
                val index = codec.dequeueOutputBuffer(info, 80_000)
                if (index >= 0) {
                    codec.releaseOutputBuffer(index, false)
                    return info.size > 0 && info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG == 0
                }
            }
            return false
        } finally {
            runCatching { codec?.release() }
            surface?.release()
            texture.release()
        }
    }
}
