#!/usr/bin/env python3
"""Regenerate synthetic stdlib-only Java serialization fixtures; no game/server code."""
import argparse
from pathlib import Path
import subprocess
import tempfile

SOURCE = 'import java.io.*;\nimport java.nio.file.*;\nimport java.util.*;\nclass LegacyFixture {\n  enum DyeColor { BLUE }\n  static ArrayList<Object> list(Object... values) { return new ArrayList<>(Arrays.asList(values)); }\n  static void save(String dir,String name,Object o) throws Exception {\n    try(var out=new ObjectOutputStream(Files.newOutputStream(Path.of(dir,name)))) { out.writeObject(o); }\n  }\n  public static void main(String[] args) throws Exception {\n    var meta=new LinkedHashMap<String,Object>();\n    meta.put("meta-type","UNSPECIFIC");meta.put("display-name","{\\"text\\":\\"Blade 🌟\\",\\"color\\":\\"gold\\"}");\n    meta.put("enchants",new LinkedHashMap<>(Map.of("DAMAGE_ALL",3)));meta.put("Damage",7);meta.put("Unbreakable",true);\n    save(args[0],"item-meta.bin",list(list(meta)));\n    meta.put("internal","opaque");save(args[0],"unknown-item.bin",list(list(meta)));\n    save(args[0],"sheep.bin",list(list(0,false,true,true,null),list(),list(true,DyeColor.BLUE),true,"Fixture sheep",list(list("minecraft:generic.max_health",8.0,list())),list(false,false)));\n    save(args[0],"command-block.bin",list("say fixture"));\n    var contents=new HashMap<Integer,Object>();\n    contents.put(0,new LinkedHashMap<>(Map.of("type","PAPER","amount",5)));\n    contents.put(1,list());\n    save(args[0],"shulker.bin",list(contents));\n    var leather=new LinkedHashMap<String,Object>();leather.put("meta-type","LEATHER_ARMOR");leather.put("ItemFlags",list("HIDE_ATTRIBUTES"));\n    var modifier=new LinkedHashMap<String,Object>();modifier.put("key","fixture:reach");modifier.put("amount",1.25);modifier.put("operation",0);modifier.put("slot","HAND");\n    leather.put("modifiers",list(new LinkedHashMap<>(Map.of("minecraft:generic.attack_damage",modifier))));\n    save(args[0],"special-item.bin",list(list(leather),list(new LinkedHashMap<>(Map.of("==","Color","RED",18,"GREEN",52,"BLUE",86)))));\n    save(args[0],"book.bin",list(list(new LinkedHashMap<>(Map.of("meta-type","BOOK_SIGNED","title","Fixture","author","Tester","pages",list("{\\"text\\":\\"Hello\\",\\"bold\\":true}"),"generation",1,"resolved",true)))));\n    var permanent=new LinkedHashMap<String,Object>();permanent.put("key","fixture:health");permanent.put("amount",2.0);permanent.put("operation",0);\n    save(args[0],"wolf-meta.bin",list(list(),list(false),list(true,"BLUE","minecraft:rusty"),true,"Fixture wolf",list(list("minecraft:generic.max_health",20.0,list(permanent))),list(false,false)));\n    save(args[0],"tamed-wolf.bin",list(list(),list(true,"FixtureOwner"),list(true,"BLUE","minecraft:rusty"),true,"Fixture wolf",list(list("minecraft:generic.max_health",20.0,list(permanent))),list(false,false)));\n    save(args[0],"fox-meta.bin",list(list(),list(),list("SNOW",true),false,null,list(),list(false,false)));\n    save(args[0],"unknown-wolf.bin",list(list(),list(false),list(true,"BLUE","minecraft:unknown"),false,null,list(),list(false,false)));\n    var cycle=new ArrayList<>();cycle.add(cycle);save(args[0],"cycle.bin",cycle);\n  }\n}\n'

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    parser.add_argument("--java", default="java")
    args = parser.parse_args()
    args.destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="coreprotect-fixtures-") as scratch:
        source = Path(scratch) / "LegacyFixture.java"
        source.write_text(SOURCE)
        subprocess.run([args.java, str(source), str(args.destination.resolve())], check=True)

if __name__ == "__main__":
    main()
