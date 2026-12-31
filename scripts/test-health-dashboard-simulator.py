"""External loopback TCP simulator for GH3036 GH-RPC and GH3220 µProtocol.
Synthetic values only; no device connections, no Janus test hooks or TX commands.
Every group is independently sequenced at 25Hz.
Run --prepare first, then --seconds 3600. The phase.txt and oracle.csv
are created beneath target/health-dashboard-simulator (or --work-dir).
Edit phase.txt to cold/valid/partial/all/zeros/motion while the simulator runs.
"""
from pathlib import Path
import argparse, csv, math, socket, struct, threading, time
ROOT = Path(__file__).resolve().parents[1] / 'target' / 'health-dashboard-simulator'
PORTS={'gh-rpc':41415,'gh-uprotocol':41416}
GROUPS={'gh-rpc':[1,2,3,0],'gh-uprotocol':[1,6,2,9]}
PHASES={
 'cold': ([0],[0,0],[0,0,0,0],[0]),
 'valid': ([72],[98,187],[800,820,0,0],[1]),
 'partial': ([0],[0,188],[0,840,805,0],[1]),
 'all': ([75],[97,190],[810,830,815,825],[1]),
 'zeros': ([0],[0,0],[0,0,0,0],[0]),
}
ACC=((0,0,512),(256,0,443),(0,-256,443),(-256,0,443))
RATE=25
ACTIVE_PHASES=tuple(PHASES)+("motion",)

def zigzag(v):
    assert -(1<<31)<=v<(1<<31)
    n=((v<<1)^(v>>31))&0xffffffff
    b=bytearray()
    while n>=128: b.append((n&127)|128); n>>=7
    b.append(n); return bytes(b)

def rpc_frame(group,n,raw,acc,algo):
    # G: absolute sample from fresh per-parameter delta history. h=RAW|GS|ALGO|TS|ID.
    sample=b''.join(zigzag(v) for v in [1|4|16|64|256,len(raw),*raw,len(acc),*acc,len(algo),*algo,n*40,0,n,group])
    assert len(sample)<230
    body=bytes((0xda,ord('G'),5,0x5d,len(sample)))+sample
    return b'\xaa\x11'+bytes([len(body)])+body+bytes([sum(body)&255])

def crc8(raw):
    crc=0xff
    for v in raw:
        crc^=v
        for _ in range(8): crc=((crc<<1)^(0x07 if crc&0x80 else 0))&255
    return crc

def uproto_frame(group,n,raw,acc,algo):
    results=b''.join(bytes([0x80+i])+struct.pack('<i',v) for i,v in enumerate(algo))
    record=bytes([n&255])+struct.pack('>hhh',*acc)+struct.pack('>4I',*raw)+bytes([len(results)])+results
    payload=bytes([group,3])+struct.pack('>I',15)+bytes([0,len(record)])+record
    msg=bytes([0xaa,0x11,0x0b,len(payload)])+payload
    return msg+bytes([crc8(msg)])

def wave(group_index,n):
    return [120000+70000*group_index+12000*i+int(4000*math.sin(n*0.12+i*0.65+group_index)) for i in range(4)]

def motion_values(j,n):
    # Synthetic gravity vectors, not measured device data. Magnitude stays near 1 g.
    t=n/RATE
    roll=math.radians(24*math.sin(t*.65+j*1.15))
    pitch=math.radians(30*math.sin(t*.44+j*.9+.3))
    acc=(round(-512*math.sin(pitch)),round(512*math.sin(roll)*math.cos(pitch)),
         round(512*math.cos(roll)*math.cos(pitch)))
    values=([round(75+9*math.sin(t*.5))],
            [round(97+2*math.sin(t*.35)),round(188+12*math.sin(t*.4+.4))],
            [round(800+35*math.sin(t*.7+i*.35)) if i<2 or (int(t)//4+i)%3!=0 else 0 for i in range(4)],
            [int((int(t)//7)%2==0)])
    return values[j],acc

def frame(protocol,j,n,phase):
    group=GROUPS[protocol][j]; raw=wave(j,n)
    algo,acc=motion_values(j,n) if phase=='motion' else (PHASES[phase][j],ACC[j])
    return (rpc_frame if protocol=='gh-rpc' else uproto_frame)(group,n,raw,acc,algo)

def prepare():
    # Cross-check the original Janus GH-RPC golden wire checksum and ZigZag format.
    golden=bytes([170,17,20,218,71,5,93,15,142,5,2,20,2,3,6,2,4,5,200,1,0,14,4,44])
    assert len(golden)==golden[2]+4 and sum(golden[3:-1])&255==golden[-1]
    assert zigzag(-3)==b'\x05' and zigzag(100)==b'\xc8\x01'
    for protocol in PORTS:
        for p in ACTIVE_PHASES:
            for j in range(4):
                wire=frame(protocol,j,1,p)
                assert wire[:2]==b'\xaa\x11'
                if protocol=='gh-rpc':
                    assert len(wire)==wire[2]+4 and sum(wire[3:-1])&255==wire[-1]
                else:
                    assert len(wire)==wire[3]+5 and crc8(wire[:-1])==wire[-1]
    with (ROOT/'oracle.csv').open('w',newline='',encoding='utf8') as f:
        w=csv.writer(f);w.writerow(['protocol','phase','function','algo_values','acc_x','acc_y','acc_z'])
        for proto,groups in GROUPS.items():
            for p,algs in PHASES.items():
                for j,g in enumerate(groups):w.writerow([proto,p,g,';'.join(map(str,algs[j])),*ACC[j]])
    with (ROOT/'motion-oracle.csv').open('w',newline='',encoding='utf8') as f:
        w=csv.writer(f);w.writerow(['protocol','sample','function','algo_values','acc_x','acc_y','acc_z'])
        for proto,groups in GROUPS.items():
            for j,g in enumerate(groups):
                samples=[motion_values(j,n) for n in range(0,501,25)]
                assert len({a for _,a in samples})>10
                assert len({tuple(v) for v,_ in samples})>1
                for n,(algo,acc) in zip(range(0,501,25),samples):
                    assert abs(math.sqrt(sum(a*a for a in acc))-512)<1
                    wire=frame(proto,j,n,'motion')
                    if proto=='gh-rpc':
                        assert len(wire)==wire[2]+4 and sum(wire[3:-1])&255==wire[-1]
                    else:
                        assert len(wire)==wire[3]+5 and crc8(wire[:-1])==wire[-1]
                    w.writerow([proto,n,g,';'.join(map(str,algo)),*acc])
    (ROOT/'phase.txt').write_text('cold\n',encoding='ascii')
    print('Wire-size/checksum and synthetic phase oracle checked.')

def serve(protocol,server,stop):
    with server,(ROOT/f'{protocol}.log').open('a',encoding='utf8',buffering=1) as log:
        log.write(f'LISTEN {server.getsockname()}\n')
        while not stop.is_set():
            try:c,_=server.accept()
            except socket.timeout:continue
            with c:
                c.settimeout(1);c.setsockopt(socket.IPPROTO_TCP,socket.TCP_NODELAY,1)
                n=0;deadline=time.monotonic();old=None; log.write('CONNECT\n')
                try:
                    while not stop.is_set():
                        p=(ROOT/'phase.txt').read_text(encoding='utf-8-sig').strip()
                        if p not in ACTIVE_PHASES:stop.wait(.05);continue
                        if p!=old:log.write(f'PHASE {p} sample={n}\n');old=p
                        c.sendall(b''.join(frame(protocol,j,n,p) for j in range(4)))
                        n+=1;deadline+=1/RATE
                        stop.wait(max(0,deadline-time.monotonic()))
                except OSError as e:log.write(f'DISCONNECT {n} frames per function {e.__class__.__name__}\n')
def main():
    global ROOT
    parser=argparse.ArgumentParser()
    parser.add_argument("--work-dir", type=Path, default=ROOT)
    parser.add_argument('--prepare',action='store_true');parser.add_argument('--seconds',type=int,default=3600)
    args=parser.parse_args()
    ROOT=args.work_dir.resolve()
    ROOT.mkdir(parents=True, exist_ok=True)
    if args.prepare:return prepare()
    if not (ROOT/'phase.txt').is_file():parser.error('Run --prepare before starting the simulator.')
    if not 1 <= args.seconds <= 86400:parser.error('--seconds must be between 1 and 86400.')
    servers={}
    try:
        for k,p in PORTS.items():
            s=socket.socket();s.bind(('127.0.0.1',p));s.listen(1);s.settimeout(.3);servers[k]=s
        stop=threading.Event()
        ts=[threading.Thread(target=serve,args=(k,s,stop)) for k,s in servers.items()]
        for t in ts:t.start()
        print(PORTS,flush=True)
        try:stop.wait(args.seconds)
        finally:
            stop.set()
            for t in ts:t.join()
    finally:
        for s in servers.values():s.close()
if __name__=='__main__':main()
