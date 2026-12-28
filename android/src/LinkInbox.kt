package io.phonehub.usb

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

object SharedLinks {
    private const val KEY="links"
    private val url=Regex("""https?://[^\s<>]+""",RegexOption.IGNORE_CASE)

    private fun prefs(context:Context)=context.getSharedPreferences("shared_links",Context.MODE_PRIVATE)
    private fun read(context:Context):JSONArray =
        runCatching { JSONArray(prefs(context).getString(KEY,"[]")) }.getOrElse { JSONArray() }

    @Synchronized fun add(context:Context,text:String):Int{
        val existing=read(context)
        val seen=(0 until existing.length()).map { existing.getJSONObject(it).getString("address") }.toMutableSet()
        var count=0
        for(match in url.findAll(text).take(20)){
            val address=match.value.trimEnd('.',',',')',']','"')
            if(address.length>4096 || !seen.add(address) || existing.length()>=300) continue
            existing.put(JSONObject().put("id",UUID.randomUUID().toString()).put("address",address))
            count++
        }
        check(prefs(context).edit().putString(KEY,existing.toString()).commit())
        return count
    }

    @Synchronized fun list(context:Context):String=read(context).toString()

    @Synchronized fun acknowledge(context:Context, ids:Set<String>){
        val existing=read(context)
        val remaining=JSONArray()
        for(i in 0 until existing.length()){
            val item=existing.getJSONObject(i)
            if(item.getString("id") !in ids)remaining.put(item)
        }
        check(prefs(context).edit().putString(KEY,remaining.toString()).commit())
    }
}

class LinkInbox : Activity() {
    override fun onCreate(state:Bundle?){
        super.onCreate(state)
        if(intent.action==Intent.ACTION_SEND && intent.type=="text/plain"){
            val text=intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString().orEmpty().take(20_000)
            val added=runCatching { SharedLinks.add(this,text) }.getOrNull()
            Toast.makeText(this,when(added){
                null->"Не удалось сохранить ссылку"
                0->"Новых ссылок нет"
                else->"Добавлено ссылок в PhoneHub: $added"
            },Toast.LENGTH_SHORT).show()
        }
        finish()
    }
}
