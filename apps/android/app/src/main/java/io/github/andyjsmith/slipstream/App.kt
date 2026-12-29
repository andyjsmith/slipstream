package io.github.andyjsmith.slipstream

import android.app.Application

class App : Application() {
    override fun onCreate() {
        super.onCreate()
        Core.init(this, filesDir.path, cacheDir.path)
    }
}
