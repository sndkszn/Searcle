// Runs on a Yandex page: uploads the image and opens the "search by photo" results.
(async()=>{
const say=t=>{(document.body||document.documentElement).textContent=t};
try{
  say("Yandex…");
const b=atob("__PNG__"),a=new Uint8Array(b.length);for(let i=0;i<b.length;i++)a[i]=b.charCodeAt(i);
let img=new Blob([a],{type:"image/png"});
try{
  const m=await createImageBitmap(img),c=new OffscreenCanvas(m.width,m.height),x=c.getContext("2d");
  x.drawImage(m,0,0);
  const j=await c.convertToBlob({type:"image/jpeg",quality:.87});
  if(j.size<img.size)img=j;
}catch(e){}
  const r=await fetch("/images-apphost/image-download?cbird=111&images_avatars_size=preview&images_avatars_namespace=images-cbir",
    {method:"POST",headers:{"Content-Type":img.type},body:img,credentials:"include"});
  const j=await r.json();
  if(!j.url)throw new Error("HTTP "+r.status);
  location.href="/images/search?rpt=imageview&url="+encodeURIComponent(j.url);
}catch(e){say("Yandex rejected the image: "+e.message);window.ipc&&window.ipc.postMessage("uploadfail")}
})();
