// Runs on www.google.com: the same submission Google's own "search by image" makes.
(async()=>{
const b=atob("__PNG__"),a=new Uint8Array(b.length);for(let i=0;i<b.length;i++)a[i]=b.charCodeAt(i);
let img=new Blob([a],{type:"image/png"});
try{
  const m=await createImageBitmap(img),c=new OffscreenCanvas(m.width,m.height),x=c.getContext("2d");
  x.drawImage(m,0,0);
  const j=await c.convertToBlob({type:"image/jpeg",quality:.87});
  if(j.size<img.size)img=j;
}catch(e){}
const f=document.createElement("form");f.method="POST";f.enctype="multipart/form-data";
f.action="https://lens.google.com/v3/upload?ep=ccm&s=&st="+Date.now();
const i=document.createElement("input");i.type="file";i.name="encoded_image";
const d=new DataTransfer();d.items.add(new File([img],img.type==="image/jpeg"?"area.jpg":"area.png",{type:img.type}));i.files=d.files;
f.appendChild(i);(document.body||document.documentElement).appendChild(f);HTMLFormElement.prototype.submit.call(f);
})();
