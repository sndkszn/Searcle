// Runs on www.google.com: the same submission Google's own "search by image" makes.
(()=>{
const b=atob("__PNG__"),a=new Uint8Array(b.length);for(let i=0;i<b.length;i++)a[i]=b.charCodeAt(i);
const f=document.createElement("form");f.method="POST";f.enctype="multipart/form-data";
f.action="https://lens.google.com/v3/upload?ep=ccm&s=&st="+Date.now();
const i=document.createElement("input");i.type="file";i.name="encoded_image";
const d=new DataTransfer();d.items.add(new File([a],"area.png",{type:"image/png"}));i.files=d.files;
f.appendChild(i);(document.body||document.documentElement).appendChild(f);HTMLFormElement.prototype.submit.call(f);
})();
