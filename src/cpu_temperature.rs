use prost::Message;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::time::timeout;
use windows::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

const FAN_CONTROL_PIPE: &str = r"\\.\pipe\FanControl";
const RPC_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_ENVELOPE_BYTES: usize = 1024;
const MAX_SENSOR_BYTES: usize = 128 * 1024;
const TEMPERATURE_TYPE: i32 = 3;

pub(super) async fn read() -> Option<f32> {
    let response = timeout(RPC_TIMEOUT, read_sensors()).await.ok()??;
    let reply = SensorReply::decode(response.as_slice()).ok()?;
    reply
        .sensors
        .iter()
        .filter_map(cpu_package_temperature)
        .max_by(f32::total_cmp)
}

fn cpu_package_temperature(sensor: &Sensor) -> Option<f32> {
    if sensor.kind != TEMPERATURE_TYPE {
        return None;
    }
    let mut path = sensor.identifier.split('/');
    if !matches!(
        (path.next(), path.next(), path.next(), path.next()),
        (
            Some(""),
            Some("amdcpu" | "intelcpu"),
            Some(_),
            Some("temperature")
        )
    ) {
        return None;
    }
    let label = sensor.name.trim().to_ascii_lowercase();
    if !matches!(
        label.as_str(),
        "cpu package" | "cpu die" | "core (tctl/tdie)" | "cpu (tctl/tdie)" | "tctl" | "tdie"
    ) {
        return None;
    }
    sensor.value.filter(|value| (-20.0..=150.0).contains(value))
}

async fn read_sensors() -> Option<Vec<u8>> {
    use transport::Data;

    let mut pipe = ClientOptions::new()
        .security_qos_flags(SECURITY_IDENTIFICATION.0)
        .open(FAN_CONTROL_PIPE)
        .ok()?;

    let mut request = Vec::new();
    for data in [
        Data::Request(transport::Request {
            method: String::from("/SensorsRPC/GetAllSensors"),
        }),
        Data::Headers(transport::Headers {}),
        Data::Payload(transport::Payload {
            size: 0,
            in_same_packet: true,
        }),
        Data::Control(2), // Client finished sending the unary request.
    ] {
        transport::Envelope { data: Some(data) }
            .encode_length_delimited(&mut request)
            .ok()?;
    }
    // The request is one Windows pipe message containing several protobuf envelopes.
    if pipe.write(&request).await.ok()? != request.len() {
        return None;
    }

    let mut response = None;
    for _ in 0..3 {
        match read_envelope(&mut pipe).await?.data? {
            Data::Headers(_) => {}
            Data::Payload(payload) if response.is_none() => {
                let size = usize::try_from(payload.size).ok()?;
                if size > MAX_SENSOR_BYTES {
                    return None;
                }
                let mut bytes = vec![0; size];
                pipe.read_exact(&mut bytes).await.ok()?;
                response = Some(bytes);
            }
            Data::Trailers(trailers) if trailers.status == 0 => return response,
            _ => return None,
        }
    }
    None
}

async fn read_envelope(pipe: &mut NamedPipeClient) -> Option<transport::Envelope> {
    let mut size = 0;
    for shift in [0, 7] {
        let byte = pipe.read_u8().await.ok()?;
        size |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 && size <= MAX_ENVELOPE_BYTES {
            let mut bytes = vec![0; size];
            pipe.read_exact(&mut bytes).await.ok()?;
            return transport::Envelope::decode(bytes.as_slice()).ok();
        }
    }
    None
}

#[derive(Message)]
struct SensorReply {
    #[prost(message, repeated, tag = "1")]
    sensors: Vec<Sensor>,
}

#[derive(Message)]
struct Sensor {
    #[prost(string, tag = "1")]
    identifier: String,
    #[prost(int32, tag = "2")]
    kind: i32,
    #[prost(string, tag = "3")]
    name: String,
    #[prost(float, optional, tag = "5")]
    value: Option<f32>,
}

// Subset of the GrpcDotNetNamedPipes transport schema needed for a unary call.
// https://github.com/cyanfish/grpc-dotnet-namedpipes/blob/master/GrpcDotNetNamedPipes/Internal/Protocol/transport.proto
mod transport {
    use prost::{Message, Oneof};

    #[derive(Message)]
    pub(super) struct Envelope {
        #[prost(oneof = "Data", tags = "1, 2, 3, 4, 5")]
        pub data: Option<Data>,
    }

    #[derive(Oneof)]
    pub(super) enum Data {
        #[prost(message, tag = "1")]
        Request(Request),
        #[prost(message, tag = "2")]
        Headers(Headers),
        #[prost(message, tag = "3")]
        Payload(Payload),
        #[prost(int32, tag = "4")]
        Control(i32),
        #[prost(message, tag = "5")]
        Trailers(Trailers),
    }

    #[derive(Message)]
    pub(super) struct Request {
        #[prost(string, tag = "1")]
        pub method: String,
    }

    #[derive(Message)]
    pub(super) struct Headers {}

    #[derive(Message)]
    pub(super) struct Payload {
        #[prost(int32, tag = "1")]
        pub size: i32,
        #[prost(bool, tag = "2")]
        pub in_same_packet: bool,
    }

    #[derive(Message)]
    pub(super) struct Trailers {
        #[prost(int32, tag = "2")]
        pub status: i32,
    }
}

#[cfg(test)]
mod tests {
    use super::{cpu_package_temperature, Sensor, TEMPERATURE_TYPE};

    #[test]
    fn requires_a_real_cpu_package_reading() {
        let mut sensor = Sensor {
            identifier: "/amdcpu/0/temperature/2".into(),
            kind: TEMPERATURE_TYPE,
            name: "Core (Tctl/Tdie)".into(),
            value: Some(50.25),
        };
        assert_eq!(cpu_package_temperature(&sensor), Some(50.25));

        sensor.value = None;
        assert_eq!(cpu_package_temperature(&sensor), None);
        sensor.value = Some(f32::NAN);
        assert_eq!(cpu_package_temperature(&sensor), None);
        sensor.value = Some(42.0);
        sensor.identifier = "/lpc/temperature/2".into();
        assert_eq!(cpu_package_temperature(&sensor), None);
    }

    #[tokio::test]
    #[ignore = "Nécessite FanControl en cours d’exécution et une sonde CPU compatible"]
    async fn reads_cpu_temperature_from_running_fan_control() {
        let reading = super::read().await.expect("Sonde CPU FanControl");
        println!("Température CPU · {reading:.2} °C");
    }
}
